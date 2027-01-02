use super::*;
use base64::Engine;
use http::{StatusCode, header};
use web_push_native::{
    Auth,
    p256::{
        SecretKey,
        elliptic_curve::{Generate, sec1::ToSec1Point},
    },
};

pub(super) const GET: &str = "/api/v1/rpc/instance_get_web_push";
pub(super) const PREPARE: &str = "/api/v1/rpc/instance_prepare_web_push";
pub(super) const REGISTER: &str = "/api/v1/rpc/instance_register_web_push";
const TEST: &str = "/api/v1/rpc/instance_test_web_push";
const PREPARE_COPY: &str = "/api/v1/rpc/instance_prepare_web_push_copy";
const COMPLETE_COPY: &str = "/api/v1/rpc/instance_complete_web_push_copy";
const REVOKE: &str = "/api/v1/rpc/instance_revoke_web_push";

fn at_origin(
    session: &Session,
    path: &str,
    payload: Value,
    origin: &str,
) -> http::Request<axum::body::Body> {
    let mut request = session.post(path, payload);
    let host = origin.strip_prefix("http://").unwrap();
    request
        .headers_mut()
        .insert(header::HOST, host.parse().unwrap());
    request
        .headers_mut()
        .insert(header::ORIGIN, origin.parse().unwrap());
    request
}

pub(super) async fn registration(
    harness: &Harness,
    owner: &Session,
    identity: &Value,
) -> (Value, fake_pop3::Seen) {
    let (account, seen) = create_pop3_account(harness, owner, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let source = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mailbox = harness.runtime().core.get_account(&account).unwrap();
            if mailbox
                .connection
                .pop3()
                .unwrap()
                .initial_sync_completed_at
                .is_some()
            {
                break mailbox.mailbox_source_id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("POP3 initial sync completed");
    let point = SecretKey::generate().public_key().to_sec1_point(false);
    // The POP3 fixture permits only 127.0.0.1. Exercise policy refusal on another loopback IP.
    (
        json!({
            "keyVersion":identity["keyVersion"],
            "subscription":{
                "endpoint":"https://127.0.0.2:8443/private-path",
                "p256dh":URL_SAFE_NO_PAD.encode(point.as_bytes()),
                "auth":URL_SAFE_NO_PAD.encode(Auth::generate()),
            },
            "sources":[{"accountId":account, "mailboxSourceId":source, "verificationHint":false}],
            "expirationTime":Utc::now().timestamp_millis() + 300_000,
            "proof":{"password":PASSWORD},
        }),
        seen,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_commands_require_csrf_and_workbench_origin_before_preparing_identity() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    for path in [
        GET,
        PREPARE,
        REGISTER,
        TEST,
        REVOKE,
        PREPARE_COPY,
        COMPLETE_COPY,
    ] {
        let missing = write("POST", path, &owner, None, json!({}));
        assert_eq!(harness.send(missing).await.status(), StatusCode::FORBIDDEN);
        let body = at_origin(&owner, path, json!({}), BODY_ORIGIN);
        assert_eq!(harness.send(body).await.status(), StatusCode::FORBIDDEN);
    }
    let mut mismatch = owner.post(PREPARE, json!({}));
    mismatch
        .headers_mut()
        .insert(header::ORIGIN, BODY_ORIGIN.parse().unwrap());
    assert_eq!(harness.send(mismatch).await.status(), StatusCode::FORBIDDEN);
    for path in [GET, PREPARE] {
        let supplied = owner.post(path, json!({"origin":PUBLIC_ORIGIN}));
        assert_eq!(
            harness.send(supplied).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    let missing = json!({"displayId":uuid::Uuid::new_v4()});
    assert_eq!(
        harness
            .auth_data(owner.post(PREPARE_COPY, missing.clone()))
            .await,
        json!({"emailId":null,"recognitionId":null})
    );
    let mut expired = missing.clone();
    expired["recognitionId"] = json!(uuid::Uuid::new_v4());
    for (path, input) in [
        (COMPLETE_COPY, missing),
        (PREPARE_COPY, expired.clone()),
        (
            COMPLETE_COPY,
            json!({"displayId":expired["displayId"],"recognitionId":"unknown"}),
        ),
    ] {
        assert_eq!(
            harness.send(owner.post(path, input)).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        harness
            .send(owner.post(COMPLETE_COPY, expired))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let empty = harness.auth_data(owner.post(GET, json!({}))).await;
    assert_eq!(
        empty,
        json!({"available":true,"identity":null,"current":null,"others":[]})
    );
    let identity = harness.auth_data(owner.post(PREPARE, json!({}))).await;
    assert_eq!(identity["publicKey"].as_str().unwrap().len(), 87);
    assert_eq!(
        identity,
        harness.auth_data(owner.post(PREPARE, json!({}))).await
    );
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_registration_and_testing_bind_to_session_and_origin_but_revocation_is_shared() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let identity = harness.auth_data(owner.post(PREPARE, json!({}))).await;
    let (request, _seen) = registration(&harness, &owner, &identity).await;
    for (pointer, status) in [
        ("/proof/password", StatusCode::UNAUTHORIZED),
        ("/subscription/p256dh", StatusCode::BAD_REQUEST),
        ("/sources/0/mailboxSourceId", StatusCode::BAD_REQUEST),
        ("/keyVersion", StatusCode::CONFLICT),
    ] {
        let mut invalid = request.clone();
        *invalid.pointer_mut(pointer).unwrap() = json!("wrong");
        assert_eq!(
            harness.send(owner.post(REGISTER, invalid)).await.status(),
            status
        );
    }
    let register = || harness.auth_data(owner.post(REGISTER, request.clone()));
    let binding = register().await;
    assert_eq!(register().await, binding);
    assert_eq!(binding["origin"], PUBLIC_ORIGIN);
    let mut expected_sources = request["sources"].clone();
    expected_sources[0]["verificationMode"] = json!("off");
    expected_sources[0]["verificationGrant"] = json!("off");
    assert_eq!(binding["sources"], expected_sources);
    assert_eq!(binding["expiresAt"], request["expirationTime"]);
    let view = harness.auth_data(owner.post(GET, json!({}))).await;
    assert_eq!(view["current"], binding);
    assert_eq!(view["others"], json!([]));
    for name in ["endpoint", "auth", "p256dh"] {
        assert!(
            !view
                .to_string()
                .contains(request["subscription"][name].as_str().unwrap())
        );
    }

    let target = json!({"id":binding["id"], "revision":binding["revision"]});
    let mut test = target.clone();
    test["proof"] = request["proof"].clone();
    for (session, origin) in [(&owner, "http://127.0.0.1:8082"), (&other, PUBLIC_ORIGIN)] {
        let view = harness
            .auth_data(at_origin(session, GET, json!({}), origin))
            .await;
        assert!(view["current"].is_null());
        let mut remote = binding.clone();
        assert!(
            remote
                .as_object_mut()
                .unwrap()
                .remove("endpointHash")
                .is_some()
        );
        remote["sources"][0]
            .as_object_mut()
            .unwrap()
            .remove("verificationGrant");
        assert_eq!(view["others"], json!([remote]));
        for (path, payload) in [(REGISTER, &request), (TEST, &test)] {
            let conflict = at_origin(session, path, payload.clone(), origin);
            assert_eq!(harness.send(conflict).await.status(), StatusCode::CONFLICT);
        }
    }
    assert_eq!(
        harness
            .send(owner.post(TEST, target.clone()))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let result = harness.auth_data(owner.post(TEST, test)).await;
    assert_eq!(result, json!({"result":"blocked"}));
    let stale = json!({"id":binding["id"], "revision":0});
    assert_eq!(
        harness.send(other.post(REVOKE, stale)).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        harness.auth_data(other.post(REVOKE, target)).await,
        json!({})
    );
    let view = harness.auth_data(owner.post(GET, json!({}))).await;
    assert_eq!(
        view,
        json!({"available":true,"identity":identity,"current":null,"others":[]})
    );
    harness.stop().await;
}

async fn next_notice(stream: &mut axum::body::Body) -> String {
    use http_body_util::BodyExt;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = stream.frame().await.unwrap().unwrap().into_data().unwrap();
            let text = std::str::from_utf8(&frame).unwrap();
            if text.contains("event: mailx-notice") || text.contains("mailx://new-mail") {
                return text.to_owned();
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn new_arrival_routes_one_display_to_bound_tabs_and_keeps_other_sessions_on_the_page_path() {
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let identity = harness.auth_data(owner.post(PREPARE, json!({}))).await;
    let (request, seen) = registration(&harness, &owner, &identity).await;
    let account = request["sources"][0]["accountId"]
        .as_str()
        .unwrap()
        .to_owned();
    let open =
        |session: &Session| harness.send(super::support::get("/api/v1/events", Some(session)));
    let mut old_tab = open(&owner).await.into_body();
    let mut unbound = open(&other).await.into_body();
    let binding = harness.auth_data(owner.post(REGISTER, request)).await;
    let mut new_tab = open(&owner).await.into_body();
    seen.deliver(fake_pop3::TestMessage::new("fresh", "From: private@example.test\r\nTo: owner@example.test\r\nSubject: private-subject\r\nMessage-ID: <fresh@example.test>\r\n\r\nPrivate\r\n"));
    harness
        .runtime()
        .core
        .accounts_refresh_sync(&account)
        .unwrap();
    let (first, second, page) = tokio::join!(
        next_notice(&mut old_tab),
        next_notice(&mut new_tab),
        next_notice(&mut unbound)
    );
    assert_eq!(first, second);
    assert!(first.contains("event: mailx-notice"));
    assert!(!first.contains("private") && !first.contains(&account));
    assert!(page.contains("mailx://new-mail") && page.contains("private-subject"));
    let data = first
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .unwrap();
    let notice: Value = serde_json::from_str(data).unwrap();
    assert_eq!(notice["decision"], "push");
    let id = json!({"displayId":notice["displayId"]});
    let ack = "/api/v1/rpc/instance_ack_web_push_focus";
    let reply = harness.auth_data(owner.post(ack, id.clone())).await;
    assert_eq!(reply, json!({"accepted":true}));
    for session in [&owner, &other] {
        assert_eq!(
            harness.auth_data(session.post(ack, id.clone())).await,
            json!({"accepted":false})
        );
        assert_eq!(
            harness
                .auth_data(session.post(PREPARE_COPY, id.clone()))
                .await,
            json!({"emailId":null,"recognitionId":null})
        );
        let click = harness
            .auth_data(session.post("/api/v1/rpc/instance_resolve_web_push_click", id.clone()))
            .await;
        assert_eq!(click, json!({"accountId":null,"emailId":null}));
    }
    let revoke = json!({"id":binding["id"],"revision":binding["revision"]});
    harness.auth_data(owner.post(REVOKE, revoke)).await;
    drop((old_tab, new_tab, unbound));
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verification_modes_are_atomic_local_reusable_and_remotely_reducible() {
    const SET: &str = "/api/v1/rpc/instance_set_web_push_verification_mode";
    const REDUCE: &str = "/api/v1/rpc/instance_reduce_web_push_verification_mode";
    let _policy = POLICY.lock().await;
    let harness = Harness::new();
    let owner = setup_owner(&harness).await;
    let (other, _) = harness.issued_session(login(json!({}))).await;
    let identity = harness.auth_data(owner.post(PREPARE, json!({}))).await;
    let (mut request, _seen) = registration(&harness, &owner, &identity).await;
    request["sources"][0]
        .as_object_mut()
        .unwrap()
        .remove("verificationHint");
    let initial = harness
        .auth_data(owner.post(REGISTER, request.clone()))
        .await;
    let mut input = json!({"id":initial["id"],"revision":initial["revision"],"sources":request["sources"],"mode":"code","endpointHash":initial["endpointHash"],"workerVersion":2});
    let get = || harness.auth_data(owner.post(GET, json!({})));
    assert_eq!(
        harness.send(owner.post(SET, input.clone())).await.status(),
        StatusCode::BAD_REQUEST
    );
    input["proof"] = request["proof"].clone();
    let mut stale_worker = input.clone();
    stale_worker["workerVersion"] = json!(1);
    assert_eq!(
        harness.send(owner.post(SET, stale_worker)).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        harness.send(other.post(SET, input.clone())).await.status(),
        StatusCode::CONFLICT
    );
    let code = harness.auth_data(owner.post(SET, input.clone())).await;
    assert_eq!(code["sources"][0]["verificationMode"], "code");
    assert_eq!(code["sources"][0]["verificationGrant"], "code");
    let mut old_page = request.clone();
    old_page["id"] = code["id"].clone();
    old_page["revision"] = code["revision"].clone();
    old_page["sources"][0]["verificationHint"] = json!(true);
    assert_eq!(
        harness.send(owner.post(REGISTER, old_page)).await.status(),
        StatusCode::CONFLICT
    );
    input.as_object_mut().unwrap().remove("proof");
    input["revision"] = code["revision"].clone();
    input["mode"] = json!("off");
    let off = harness.auth_data(owner.post(SET, input.clone())).await;
    assert_eq!(off["sources"][0]["verificationGrant"], "code");
    assert_eq!(
        harness.send(owner.post(SET, input.clone())).await.status(),
        StatusCode::CONFLICT
    );
    input["revision"] = off["revision"].clone();
    input["mode"] = json!("code");
    let resumed = harness.auth_data(owner.post(SET, input.clone())).await;
    let (account, seen) = add_maildrop(
        &harness,
        &owner,
        None,
        fake_pop3::Script::new("owner", PASSWORD),
        "second@example.test",
    )
    .await;
    wait_for_pop3_round(&seen, 0).await;
    let source = harness
        .runtime()
        .core
        .get_account(&account)
        .unwrap()
        .mailbox_source_id;
    let other_source = json!({"accountId":account,"mailboxSourceId":source});
    request["sources"]
        .as_array_mut()
        .unwrap()
        .push(other_source);
    request["id"] = resumed["id"].clone();
    request["revision"] = resumed["revision"].clone();
    let both = harness
        .auth_data(owner.post(REGISTER, request.clone()))
        .await;
    let mode = |binding: &Value, account: &Value| {
        binding["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["accountId"] == *account)
            .unwrap()["verificationMode"]
            .clone()
    };
    assert_eq!(mode(&both, &request["sources"][0]["accountId"]), "code");
    assert_eq!(mode(&both, &request["sources"][1]["accountId"]), "off");
    input["revision"] = both["revision"].clone();
    input["sources"] = request["sources"].clone();
    assert_eq!(
        harness.send(owner.post(SET, input.clone())).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(get().await["current"], both);
    let mut remote = json!({"id":both["id"],"revision":both["revision"],"sources":input["sources"],"mode":"code"});
    assert_eq!(
        harness
            .send(other.post(REDUCE, remote.clone()))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    remote["mode"] = json!("hint");
    let lowered = harness.auth_data(other.post(REDUCE, remote)).await;
    assert_eq!(mode(&lowered, &request["sources"][0]["accountId"]), "hint");
    assert_eq!(mode(&lowered, &request["sources"][1]["accountId"]), "off");
    assert!(lowered["sources"][0].get("verificationGrant").is_none());
    input["revision"] = lowered["revision"].clone();
    assert_eq!(
        harness.send(owner.post(SET, input.clone())).await.status(),
        StatusCode::BAD_REQUEST
    );
    input["proof"] = request["proof"].clone();
    let result = harness.auth_data(owner.post(SET, input.clone())).await;
    assert_eq!(
        result["revision"].as_u64(),
        Some(lowered["revision"].as_u64().unwrap() + 1)
    );
    assert!(
        result["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["verificationMode"] == "code")
    );
    input.as_object_mut().unwrap().remove("proof");
    input["revision"] = result["revision"].clone();
    // Hide both codes locally, leaving one hint and one disabled source.
    for (source, mode) in request["sources"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["hint", "off"])
    {
        input["sources"] = json!([source]);
        input["mode"] = json!(mode);
        let hidden = harness.auth_data(owner.post(SET, input.clone())).await;
        assert!(
            hidden["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["verificationGrant"] == "code")
        );
        input["revision"] = hidden["revision"].clone();
    }
    input["sources"] = request["sources"].clone();
    let mut reduce = json!({"id":result["id"],"revision":input["revision"],"sources":input["sources"],"mode":"hint"});
    let limited = harness.auth_data(other.post(REDUCE, reduce.clone())).await;
    assert_eq!(mode(&limited, &request["sources"][0]["accountId"]), "hint");
    assert_eq!(mode(&limited, &request["sources"][1]["accountId"]), "off");
    assert!(
        get().await["current"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["verificationGrant"] == "hint")
    );
    reduce["revision"] = limited["revision"].clone();
    assert_eq!(harness.auth_data(other.post(REDUCE, reduce)).await, limited);
    input["revision"] = limited["revision"].clone();
    input["mode"] = json!("code");
    assert_eq!(
        harness.send(owner.post(SET, input.clone())).await.status(),
        StatusCode::BAD_REQUEST
    );
    input["mode"] = json!("off");
    input["revoke"] = json!(true);
    let revoked = harness.auth_data(owner.post(SET, input)).await;
    assert!(
        revoked["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["verificationGrant"] == "off")
    );
    harness.stop().await;
}
