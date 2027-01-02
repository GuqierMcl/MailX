use super::*;
use http::StatusCode;

const LIST: &str = "/api/v1/rpc/instance_list_notification_targets";
const SAVE: &str = "/api/v1/rpc/instance_save_notification_target";
const ENABLE: &str = "/api/v1/rpc/instance_enable_notification_target";
const DISABLE: &str = "/api/v1/rpc/instance_disable_notification_target";
const RECONFIRM: &str = "/api/v1/rpc/instance_reconfirm_notification_target";

async fn mailbox_source(harness: &Harness, account: &str) -> Value {
    let mailbox = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mailbox = harness.runtime().core.get_account(account).unwrap();
            if mailbox
                .connection
                .pop3()
                .unwrap()
                .initial_sync_completed_at
                .is_some()
            {
                break mailbox;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    json!({"accountId":account,"mailboxSourceId":mailbox.mailbox_source_id})
}

async fn webhook(harness: &Harness, account: &str, url: &str) -> Value {
    json!({
        "proof":{"password": PASSWORD}, "name":"Receiver",
        "sources":[mailbox_source(harness, account).await],
        "destination":{"kind":"webhook","url":{"action":"replace","value":url},
                       "token":{"action":"replace","value":"synthetic-secret"}},
        "template":{"title":"Inbox","text":"{{count}} new"},"confirmHttp":true
    })
}

fn proof(mut target: Value) -> Value {
    target["proof"] = json!({"password": PASSWORD});
    target
}

async fn list(harness: &Harness, owner: &Session) -> Value {
    let data = harness.auth_data(owner.post(LIST, json!({}))).await;
    assert_eq!(data["available"], true);
    assert!(!data.to_string().contains("synthetic-secret"));
    assert!(!data.to_string().contains("private-path"));
    data["targets"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn target_management_checks_proof_revision_origin_atomicity_and_settings_recovery() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let (account, seen) = create_pop3_account(&harness, &owner, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let request = webhook(&harness, &account, "http://127.0.0.1:9/private-path").await;
    assert_eq!(list(&harness, &owner).await, json!([]));
    assert_eq!(
        harness
            .send(write("POST", SAVE, &owner, None, request.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let mut wrong_origin = owner.post(SAVE, request.clone());
    wrong_origin.headers_mut().insert(
        http::header::ORIGIN,
        "https://other.example.test".parse().unwrap(),
    );
    assert_eq!(
        harness.send(wrong_origin).await.status(),
        StatusCode::FORBIDDEN
    );
    for (pointer, value, status) in [
        ("/proof/password", json!("wrong"), StatusCode::UNAUTHORIZED),
        ("/confirmHttp", json!(false), StatusCode::BAD_REQUEST),
        (
            "/sources/0/mailboxSourceId",
            json!("changed"),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let mut invalid = request.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            harness.send(owner.post(SAVE, invalid)).await.status(),
            status
        );
    }
    let saved = harness.auth_data(owner.post(SAVE, request.clone())).await;
    let targets = list(&harness, &owner).await;
    assert_eq!(targets[0]["state"], "disabled");
    assert_eq!(targets[0]["destination"]["tokenSet"], true);
    let db = rusqlite::Connection::open(harness.data.path().join(AUTH_DB)).unwrap();
    let sealed = || {
        db.query_row("SELECT config FROM notification_targets", [], |r| {
            r.get::<_, Vec<u8>>(0)
        })
        .unwrap()
    };
    let before = sealed();
    assert!(!String::from_utf8_lossy(&before).contains("synthetic-secret"));
    let mut edit = request;
    edit["id"] = saved["id"].clone();
    edit["revision"] = saved["revision"].clone();
    edit["destination"]["url"] = json!({"action":"keep"});
    edit["destination"]["token"]["value"] = json!("second-synthetic-secret");
    for table in ["audit_log", "notification_sources", "notification_targets"] {
        db.execute_batch(&format!(
            "CREATE TRIGGER fail BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'test'); END"
        ))
        .unwrap();
        assert_eq!(
            harness.send(owner.post(SAVE, edit.clone())).await.status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        db.execute_batch("DROP TRIGGER fail").unwrap();
        assert_eq!(sealed(), before);
        assert_eq!(list(&harness, &owner).await, targets);
    }
    let (first, second) = tokio::join!(
        harness.send(owner.post(SAVE, edit.clone())),
        harness.send(other.post(SAVE, edit))
    );
    let mut statuses = [first.status(), second.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_ne!(sealed(), before);
    drop(db);
    let changed = json!({"id":saved["id"],"revision":2});
    let enabled = harness.auth_data(owner.post(ENABLE, proof(changed))).await;
    assert_eq!(enabled["revision"], 3);
    assert_eq!(list(&harness, &owner).await[0]["state"], "enabled");
    let (data, config) = harness.stop().await;
    let path = data.path().join("mail/settings.json");
    let mut prefs: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let muted = &mut prefs["settings"]["notifications"]["mutedAccounts"];
    assert!(muted.is_array());
    *muted = json!(false);
    std::fs::write(path, serde_json::to_vec(&prefs).unwrap()).unwrap();
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let paused = list(&reopened, &owner).await;
    assert_eq!(paused[0]["state"], "paused");
    assert_eq!(paused[0]["pauseReason"], "settings");
    let (data, config) = reopened.stop().await;
    let reopened = Harness::open(data, config);
    wait_for_ready(&reopened.app).await;
    let target = list(&reopened, &owner).await[0].clone();
    assert_eq!(target["state"], "paused");
    let reference = json!({"id":target["id"],"revision":target["revision"]});
    reopened
        .auth_data(owner.post(DISABLE, reference.clone()))
        .await;
    assert_eq!(list(&reopened, &owner).await[0]["state"], "paused");
    reopened
        .auth_data(owner.post(RECONFIRM, proof(reference)))
        .await;
    assert_eq!(list(&reopened, &owner).await[0]["state"], "disabled");
    assert!(reopened.state.shutdown().await);
}

fn mail(uid: &str, sender: &str) -> fake_pop3::TestMessage {
    fake_pop3::TestMessage::new(
        uid,
        &format!(
            "From: {sender}@example.test\r\nTo: owner@example.test\r\nSubject: private-{uid}\r\nMessage-ID: <{uid}@example.test>\r\n\r\nPrivate content\r\n"
        ),
    )
}

async fn enable_hook_and_browser(
    harness: &Harness,
    owner: &Session,
) -> (Value, std::net::TcpListener) {
    let identity = harness
        .auth_data(owner.post(web_push::PREPARE, json!({})))
        .await;
    let (mut request, _seen) = web_push::registration(harness, owner, &identity).await;
    request["sources"][0]["verificationHint"] = json!(true);
    let account = request["sources"][0]["accountId"].as_str().unwrap();
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/private-path", listener.local_addr().unwrap());
    let target = webhook(harness, account, &url).await;
    let saved = harness.auth_data(owner.post(SAVE, target)).await;
    harness.auth_data(owner.post(ENABLE, proof(saved))).await;
    let grant = harness
        .auth_data(owner.post(web_push::REGISTER, request))
        .await;
    assert_eq!(grant["sources"][0]["verificationHint"], true);
    (grant, listener)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_repair_revokes_only_affected_grants_across_two_restarts() {
    let _policy = POLICY.lock().await;
    for damage in ["missing", "invalid", "preview"] {
        let harness = Harness::new();
        let owner = setup_owner(&harness).await;
        let (grant, listener) = enable_hook_and_browser(&harness, &owner).await;
        let (data, config) = harness.stop().await;
        let path = data.path().join("mail/settings.json");
        match damage {
            "missing" => std::fs::remove_file(&path).unwrap(),
            "invalid" => std::fs::write(&path, b"{").unwrap(),
            _ => {
                let mut settings: Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                assert!(
                    settings["settings"]["notifications"]
                        .as_object_mut()
                        .unwrap()
                        .remove("showPreview")
                        .is_some()
                );
                std::fs::write(&path, serde_json::to_vec(&settings).unwrap()).unwrap();
            }
        }
        let mut reopened = Harness::open(data, config);
        for restart in 1..=2 {
            wait_for_ready(&reopened.app).await;
            let restored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let prefs = &restored["settings"]["notifications"];
            assert_eq!(prefs["enabled"], true);
            assert_eq!(prefs["showPreview"], true);
            let targets = list(&reopened, &owner).await;
            let view = reopened
                .auth_data(owner.post(web_push::GET, json!({})))
                .await;
            if damage == "preview" {
                assert_eq!(targets[0]["state"], "enabled");
                assert_eq!(view["current"]["id"], grant["id"]);
                assert_eq!(view["current"]["sources"][0]["verificationHint"], false);
            } else {
                assert_eq!(targets[0]["state"], "paused");
                assert_eq!(targets[0]["pauseReason"], "settings");
                assert_eq!(view["current"], Value::Null);
                assert_eq!(view["others"], json!([]));
            }
            if restart == 1 {
                let (data, config) = reopened.stop().await;
                reopened = Harness::open(data, config);
            }
        }
        reopened.stop().await;
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

fn backup_request(
    owner: &Session,
    path: &str,
    passphrase: &str,
    bytes: &[u8],
) -> http::Request<axum::body::Body> {
    let boundary = Uuid::new_v4();
    let metadata = json!({"passphrase": passphrase});
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{metadata}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"test.mailxbak\"\r\n\r\n"
    ).into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut request = owner.post(path, json!({}));
    request.headers_mut().insert(
        http::header::CONTENT_TYPE,
        format!("multipart/form-data; boundary={boundary}")
            .parse()
            .unwrap(),
    );
    *request.body_mut() = axum::body::Body::from(body);
    request
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_restores_portable_rules_but_grants_remain_instance_local() {
    use http_body_util::BodyExt;

    let _policy = POLICY.lock().await;
    let source = Harness::new();
    let owner = setup_owner(&source).await;
    let (grant, listener) = enable_hook_and_browser(&source, &owner).await;
    let update = "/api/v1/rpc/settings_update";
    let account = &grant["sources"][0]["accountId"];
    let prefs = json!({"mutedAccounts":[account], "mutedSenders":["muted@example.test"], "scope":"priorityOnly"});
    source
        .auth_data(owner.post(update, json!({"request":{"notifications":prefs}})))
        .await;
    let passphrase = Uuid::new_v4().to_string();
    let mut archives = Vec::new();
    for include in [false, true] {
        let response = source
            .send(owner.post(
                "/api/v1/e2ee/backup/export",
                json!({
                    "passphrase":passphrase, "includeSecrets": include
                }),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        archives.push((include, bytes));
    }
    assert_eq!(list(&source, &owner).await[0]["state"], "enabled");
    assert_eq!(
        source.auth_data(owner.post(web_push::GET, json!({}))).await["current"],
        grant
    );
    source.stop().await;
    for (include, bytes) in archives {
        let destination = Harness::new();
        let local = setup_owner(&destination).await;
        let patch = json!({"request":{"notifications":{"enabled":false,"showPreview":false,"whenFocused":true}}});
        let before = destination.auth_data(local.post(update, patch)).await;
        let read = || destination.auth_data(local.post("/api/v1/rpc/settings_get", json!({})));
        let preview = destination
            .auth_data(backup_request(
                &local,
                "/api/v1/e2ee/backup/preview",
                &passphrase,
                &bytes,
            ))
            .await;
        assert_eq!(preview["hasRemoteSecrets"], include);
        assert_eq!(read().await["revision"], before["revision"]);
        assert!(
            destination
                .runtime()
                .core
                .accounts_list()
                .unwrap()
                .is_empty()
        );
        let result = destination
            .auth_data(backup_request(
                &local,
                "/api/v1/e2ee/backup/import",
                &passphrase,
                &bytes,
            ))
            .await;
        assert!(result["appliedRecords"].as_u64().unwrap() > 0);
        let after = read().await;
        let notifications = &after["settings"]["notifications"];
        for field in ["mutedAccounts", "mutedSenders", "scope"] {
            assert_eq!(notifications[field], prefs[field]);
        }
        assert_eq!(notifications["enabled"], false);
        assert_eq!(notifications["showPreview"], false);
        assert_eq!(notifications["whenFocused"], true);
        assert_eq!(list(&destination, &local).await, json!([]));
        let view = destination
            .auth_data(local.post(web_push::GET, json!({})))
            .await;
        assert!(view["identity"].is_null() && view["current"].is_null());
        assert_eq!(view["others"], json!([]));
        destination.stop().await;
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

async fn receive(rx: &mut tokio::sync::mpsc::Receiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(12), rx.recv())
        .await
        .expect("hook called")
        .unwrap()
}

async fn sync_arrivals(
    harness: &Harness,
    account: &str,
    seen: &fake_pop3::Seen,
    messages: Vec<fake_pop3::TestMessage>,
) {
    let mut events = harness.runtime().subscribe_sse();
    let before = pop3_rounds(seen);
    for message in messages {
        seen.deliver(message);
    }
    harness
        .runtime()
        .core
        .accounts_refresh_sync(account)
        .unwrap();
    wait_for_pop3_round(seen, before).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if events.recv().await.unwrap().event == "mailx://new-mail" {
                return;
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pop3_notification_recognition_uses_stored_mime_without_another_download() {
    use mailx_core::{VerificationCodeState, mail::verification_code::MAX_EML_BYTES};

    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (account, seen) = create_pop3_account(&harness, &owner, None).await;
    mailbox_source(&harness, &account).await;
    let candidate = |uid, body: &str| {
        fake_pop3::TestMessage::new(
            uid,
            &format!(
                "From: sender@example.test\r\nTo: owner@example.test\r\nSubject: Your verification code {uid}\r\nMessage-ID: <{uid}@example.test>\r\nContent-Type: text/plain\r\n\r\n{body}\r\n"
            ),
        )
    };
    let hit = "Your verification code: 482913";
    let large = format!(
        "{hit}\r\n{}",
        format!("{}\r\n", "x".repeat(510)).repeat(MAX_EML_BYTES / 512)
    );
    let messages = vec![
        candidate("unique", hit),
        candidate("none", "No further action is required."),
        candidate("ambiguous", "Verification code: 123456 or 654321"),
        candidate("oversized", &large),
        candidate("header-only", hit).reported_as(256 * 1024 * 1024),
    ];
    sync_arrivals(&harness, &account, &seen, messages).await;
    let page = harness
        .auth_data(owner.post(
            "/api/v1/rpc/emails_list",
            json!({"query":{"accountIds":[account],"folderRole":"inbox"}}),
        ))
        .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    let downloads = || {
        seen.commands()
            .iter()
            .filter(|cmd| cmd.starts_with("RETR "))
            .count()
    };
    assert_eq!(downloads(), 4);
    let runtime = harness.runtime();
    let core = &runtime.core;
    for item in items {
        let id = item["id"].as_str().unwrap();
        let case = item["subject"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap();
        let expected = match case {
            "unique" => VerificationCodeState::Ready,
            "none" => VerificationCodeState::NotFound,
            "ambiguous" => VerificationCodeState::Ambiguous,
            "oversized" | "header-only" => VerificationCodeState::Unavailable,
            _ => panic!("unexpected synthetic message"),
        };
        let before = core.get_email(id).unwrap();
        assert_eq!(
            core.cached_verification_code_status(id).unwrap().state,
            VerificationCodeState::Unchecked
        );
        for _ in 0..2 {
            let found = core
                .notification_verification_code(id.to_owned())
                .await
                .unwrap()
                .is_some();
            assert_eq!(found, expected == VerificationCodeState::Ready, "{case}");
        }
        let status = core
            .verification_code_status(id.to_owned(), true)
            .await
            .unwrap();
        assert_eq!(status.state, expected, "{case}");
        if case == "unique" {
            // Page and notification actions share this completion routine.
            // Its response must contain only the post-copy mail state.
            let outcome = harness
                .auth_data(owner.post(
                    "/api/v1/rpc/emails_copy_verification_code",
                    json!({"emailId":id,"recognitionId":status.recognition_id}),
                ))
                .await;
            assert_eq!(
                outcome,
                json!({"emailId":id,"accountId":account,
                "markedRead":false,"cleanup":"disabled","deletion":null})
            );
        }
        assert!(core.get_email(id).unwrap() == before, "{case}");
    }
    assert_eq!(downloads(), 4);
    drop(runtime);
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mute_then_unmute_cancels_only_the_affected_mailbox_retry() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (a, first) = create_pop3_account(&harness, &owner, None).await;
    let (b, second) = add_maildrop(
        &harness,
        &owner,
        None,
        fake_pop3::Script::new("owner", PASSWORD),
        "second@example.test",
    )
    .await;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = format!("http://{}/private-path", listener.local_addr().unwrap());
    let mut request = webhook(&harness, &a, &url).await;
    request["sources"]
        .as_array_mut()
        .unwrap()
        .push(mailbox_source(&harness, &b).await);
    let target = harness.auth_data(owner.post(SAVE, request)).await;
    harness.auth_data(owner.post(ENABLE, proof(target))).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let gate = Arc::new(tokio::sync::Notify::new());
    let release = gate.clone();
    let server = Router::new().route(
        "/private-path",
        post(move |Json(payload): Json<Value>| async move {
            let hold = payload["count"] == 1;
            tx.send(payload).await.unwrap();
            if hold {
                gate.notified().await;
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::NO_CONTENT
            }
        }),
    );
    let hook = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    sync_arrivals(&harness, &a, &first, vec![mail("a", "sender")]).await;
    let pending = receive(&mut rx).await;
    assert_eq!(pending["count"], 1);
    let set_muted = |accounts: Value| {
        harness.auth_data(owner.post(
            "/api/v1/rpc/settings_update",
            json!({"request":{"notifications":{"mutedAccounts":accounts}}}),
        ))
    };
    set_muted(json!([a])).await;
    sync_arrivals(&harness, &a, &first, vec![mail("a-muted", "sender")]).await;
    sync_arrivals(
        &harness,
        &b,
        &second,
        vec![mail("b1", "sender"), mail("b2", "sender")],
    )
    .await;
    set_muted(json!([])).await;
    release.notify_one();
    // Both sources target the same serial queue. B cannot pass a retry of A.
    let other = receive(&mut rx).await;
    assert_eq!(other["count"], 2);
    assert_ne!(other["deliveryId"], pending["deliveryId"]);
    sync_arrivals(
        &harness,
        &a,
        &first,
        vec![
            mail("a1", "sender"),
            mail("a2", "sender"),
            mail("a3", "sender"),
        ],
    )
    .await;
    let restored = receive(&mut rx).await;
    assert_eq!(restored["count"], 3);
    assert!(rx.try_recv().is_err());
    harness.stop().await;
    hook.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn webhook_receives_only_confirmed_incremental_arrivals_after_logout_and_during_startup() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let script =
        fake_pop3::Script::new("owner", PASSWORD).with_messages(vec![mail("history", "sender")]);
    let (account, seen) = create_with_maildrop(&harness, &owner, None, script).await;
    wait_for_pop3_round(&seen, 0).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(10);
    let server = Router::new().route(
        "/private-path",
        post(
            move |headers: http::HeaderMap, Json(payload): Json<Value>| async move {
                assert!(headers[http::header::AUTHORIZATION] == "Bearer synthetic-secret");
                assert_eq!(payload.as_object().unwrap().len(), 5);
                tx.send(payload).await.unwrap();
                StatusCode::NO_CONTENT
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/private-path", listener.local_addr().unwrap());
    let hook = tokio::spawn(async move {
        axum::serve(listener, server).await.unwrap();
    });
    let mut prefs = harness
        .runtime()
        .settings
        .get()
        .unwrap()
        .settings
        .notifications;
    prefs.enabled = true;
    prefs.show_preview = false;
    prefs.muted_senders = vec!["muted@example.test".into()];
    harness
        .auth_data(write(
            "PATCH",
            "/api/v1/settings",
            &owner,
            Some(&owner.csrf),
            json!({"notifications":prefs}),
        ))
        .await;
    let request = webhook(&harness, &account, &url).await;
    let target = harness.auth_data(owner.post(SAVE, request)).await;
    assert!(rx.try_recv().is_err());
    let result = harness
        .auth_data(owner.post(
            "/api/v1/rpc/instance_test_notification_target",
            proof(target.clone()),
        ))
        .await;
    assert_eq!(result["result"], "accepted");
    let sample = receive(&mut rx).await;
    assert_eq!(sample["event"], "test");
    assert_eq!(sample["count"], 2);
    assert_eq!(list(&harness, &owner).await[0]["state"], "disabled");
    let enabled = harness.auth_data(owner.post(ENABLE, proof(target))).await;
    harness
        .auth_data(owner.post("/api/v1/auth/logout", json!({})))
        .await;
    let before = pop3_rounds(&seen);
    for (id, sender) in [("a", "sender"), ("b", "muted"), ("c", "sender")] {
        seen.deliver(mail(id, sender));
    }
    harness
        .runtime()
        .core
        .accounts_refresh_sync(&account)
        .unwrap();
    wait_for_pop3_round(&seen, before).await;
    let payload = receive(&mut rx).await;
    assert_eq!(payload["event"], "newMail");
    assert_eq!(payload["count"], 2);
    assert_eq!(payload["title"], "Inbox");
    assert_eq!(payload["text"], "2 new");
    assert_ne!(payload["deliveryId"], sample["deliveryId"]);
    let (browser, _) = harness.issued_session(login(json!({}))).await;
    drop(harness.runtime().subscribe_sse());
    let mut sse = harness.runtime().subscribe_sse();
    let _second = harness.runtime().subscribe_sse();
    assert!(rx.try_recv().is_err());
    let disabled = harness.auth_data(browser.post(DISABLE, enabled)).await;
    seen.deliver(mail("disabled", "sender"));
    harness
        .runtime()
        .core
        .accounts_refresh_sync(&account)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = sse.recv().await.unwrap();
            if event.event == "mailx://new-mail" {
                break;
            }
        }
    })
    .await
    .unwrap();
    let inbox = harness
        .auth_data(browser.post(
            "/api/v1/rpc/emails_list",
            json!({"query":{"accountIds":[account],"folderRole":"inbox"}}),
        ))
        .await;
    assert!(
        inbox["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["subject"] == "private-disabled")
    );
    assert!(rx.try_recv().is_err());
    harness
        .auth_data(browser.post(ENABLE, proof(disabled)))
        .await;
    let (data, config) = harness.stop().await;
    seen.deliver(mail("restart", "sender"));
    let reopened = Harness::open(data, config);
    let startup = receive(&mut rx).await;
    assert_eq!(startup["count"], 1);
    assert!(rx.try_recv().is_err());
    assert!(reopened.state.shutdown().await);
    hook.abort();
}

/// An HTTP CONNECT proxy that records each tunnel request and never forwards it.
async fn refusing_proxy() -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen, requests) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let mut client = BufReader::new(client);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                if client.read_line(&mut head).await.unwrap_or(0) == 0 {
                    break;
                }
            }
            let _ = seen.send(head);
            let _ = client
                .get_mut()
                .write_all(b"HTTP/1.1 502 Unreachable\r\n\r\n")
                .await;
        }
    });
    (port, requests)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notifications_follow_the_default_proxy_without_falling_back() {
    const TEST: &str = "/api/v1/rpc/instance_test_notification_target";
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (account, seen) = create_pop3_account(&harness, &owner, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (receiver, mut direct) = tokio::sync::mpsc::channel(4);
    let receiver_port = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = axum::Router::new().route(
            "/private-path",
            axum::routing::post(move || {
                let receiver = receiver.clone();
                async move {
                    receiver.send(()).await.unwrap();
                    http::StatusCode::NO_CONTENT
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    };
    let (proxy_port, mut tunnels) = refusing_proxy().await;
    let mut targets = Vec::new();
    for url in [
        "https://push.invalid/private-path".to_owned(),
        format!("http://127.0.0.1:{receiver_port}/private-path"),
    ] {
        let request = webhook(&harness, &account, &url).await;
        targets.push(harness.auth_data(owner.post(SAVE, request)).await);
    }
    let route = async |username: &str| {
        harness
            .auth_data(owner.post(
                "/api/v1/rpc/settings_update",
                json!({"request":{"network":{"route":{"kind":"custom","proxyKind":"httpConnect",
                "host":"127.0.0.1","port":proxy_port,"username":username}}}}),
            ))
            .await
    };
    let network = async |revision: u32, custom: bool| {
        harness
            .auth_data(owner.post(
                "/api/v1/rpc/instance_update_network",
                json!({"revision":revision,"allowPrivateOutbound":false,
                "allowedPrivateHosts":["127.0.0.1"],"allowCustomProxies":custom}),
            ))
            .await["revision"]
            .as_u64()
            .unwrap() as u32
    };
    let test = async |target: &Value| {
        harness
            .auth_data(owner.post(TEST, proof(target.clone())))
            .await["result"]
            .clone()
    };
    let current = harness.auth_data(owner.post(GET_SETTINGS, json!({}))).await["revision"]
        .as_u64()
        .unwrap() as u32;
    route("").await;
    let revision = network(current, true).await;
    // The name does not exist locally. Only the proxy is asked to resolve it.
    assert_eq!(test(&targets[0]).await, "notSent");
    let request = tunnels.recv().await.unwrap();
    assert!(request.starts_with("CONNECT push.invalid:443 HTTP/1.1\r\n"));
    assert!(!request.contains("synthetic-secret"));
    // An allowed private receiver stays reachable without the proxy.
    assert_eq!(test(&targets[1]).await, "accepted");
    direct.recv().await.unwrap();
    assert!(tunnels.try_recv().is_err());

    tokio::time::sleep(Duration::from_secs(5)).await;
    network(revision, false).await;
    assert_eq!(test(&targets[0]).await, "blocked");
    tokio::time::sleep(Duration::from_secs(5)).await;
    // The configured account has no stored password. Nothing may leave.
    route("synthetic-user").await;
    assert_eq!(test(&targets[0]).await, "proxyPassword");
    assert_eq!(test(&targets[1]).await, "proxyPassword");
    assert!(tunnels.try_recv().is_err());
    assert!(direct.try_recv().is_err());
    assert!(harness.state.shutdown().await);
}
