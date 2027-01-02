use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use super::send::validate_upload_url;
use super::*;
use crate::{
    accounts::{
        AccountService,
        backend::MailBackend,
        oauth::create_request,
        sync_plan::GraphPlan,
        types::{AccountProfileInput, MailConnection, RouteInput, UpdateAccountRouteRequest},
    },
    auth::{
        GrantBinding, MailEndpointPolicy, ProviderRegistration, TokenSet, VerifiedAuthorization,
        credential::ProtocolCredential,
    },
    mail::FolderRole,
    net::{NetRoute, http::KeptConnection},
    secrets::{SecretValue, test_support::MemorySecrets},
    smtp::message::SmtpEnvelope,
    storage::{Flag, graph::UID_VALIDITY, messages::SyncTarget},
    sync::{folders::FolderRecord, headers::MessageRecord},
};

#[derive(Clone, Debug)]
pub(crate) struct RecordedRequest {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) headers: HashMap<String, String>,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct MockReply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl MockReply {
    pub(crate) fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: serde_json::to_vec(&value).unwrap(),
        }
    }
    pub(crate) fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: Vec::new(),
        }
    }
    pub(crate) fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type,
            body,
        }
    }
}

async fn read_http_request(socket: &mut tokio::net::TcpStream) -> Option<RecordedRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = socket.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    Some(RecordedRequest {
        method,
        path,
        headers,
        body,
    })
}

pub(crate) async fn spawn_mock_graph<F>(handler: F) -> (Url, Arc<Mutex<Vec<RecordedRequest>>>)
where
    F: Fn(&RecordedRequest, &Url) -> MockReply + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = Url::parse(&format!("http://127.0.0.1:{}/v1.0", addr.port())).unwrap();
    let base_for_task = base.clone();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_for_task = recorded.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let base = base_for_task.clone();
            let recorded = recorded_for_task.clone();
            let handler = handler.clone();
            tokio::spawn(async move {
                if let Some(req) = read_http_request(&mut socket).await {
                    let reply = handler(&req, &base);
                    recorded.lock().unwrap().push(req);
                    let resp = format!(
                        "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        reply.status,
                        reply.content_type,
                        reply.body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.write_all(&reply.body).await;
                    let _ = socket.shutdown().await;
                }
            });
        }
    });
    (base, recorded)
}

fn test_plan(base_url: Url) -> GraphPlan {
    GraphPlan {
        mailbox_source_id: "src-1".into(),
        base_url,
        credential: ProtocolCredential::OAuth2(SecretValue::new("test-graph-token".into())),
        route: NetRoute::default(),
    }
}

#[test]
fn upload_url_validation_allows_trusted_microsoft_https_and_rejects_untrusted() {
    let global_base = Url::parse("https://graph.microsoft.com/v1.0").unwrap();
    let china_base = Url::parse("https://microsoftgraph.chinacloudapi.cn/v1.0").unwrap();

    // Global Graph allows global Microsoft upload hosts.
    assert!(
        validate_upload_url(
            "https://outlook.office.com/api/v2.0/me/messages/1/upload?sig=abc",
            &global_base,
        )
        .is_ok()
    );
    assert!(
        validate_upload_url("https://graph.microsoft.com/upload/session", &global_base).is_ok()
    );
    assert!(validate_upload_url("https://storage.live.com/upload/session", &global_base).is_ok());
    assert!(validate_upload_url("https://upload.office365.com/session", &global_base).is_ok());
    assert!(validate_upload_url("http://127.0.0.1:8080/upload", &global_base).is_ok());

    // Global Graph strictly rejects 21Vianet China Cloud upload hosts.
    assert!(
        validate_upload_url(
            "https://microsoftgraph.chinacloudapi.cn/upload/session",
            &global_base,
        )
        .is_err()
    );
    assert!(
        validate_upload_url("https://partner.outlook.cn/upload/session", &global_base).is_err()
    );

    // China 21Vianet Graph allows reviewed 21Vianet upload hosts and rejects global hosts.
    assert!(
        validate_upload_url(
            "https://microsoftgraph.chinacloudapi.cn/upload/session",
            &china_base,
        )
        .is_ok()
    );
    assert!(
        validate_upload_url(
            "https://partner.outlook.cn/api/v2.0/me/messages/1/upload?sig=abc",
            &china_base,
        )
        .is_ok()
    );
    assert!(
        validate_upload_url(
            "https://upload.partner.microsoftonline.cn/session",
            &china_base,
        )
        .is_ok()
    );
    assert!(validate_upload_url("https://outlook.office.com/upload/session", &china_base).is_err());
    assert!(
        validate_upload_url("https://graph.microsoft.com/upload/session", &china_base).is_err()
    );
    assert!(validate_upload_url("https://upload.office365.com/session", &china_base).is_err());
    assert!(
        validate_upload_url("https://chinacloudapi.cn.evil.example/upload", &china_base).is_err()
    );
    // Label-boundary checks: suffix without dot separator must be rejected.
    assert!(
        validate_upload_url("https://evilchinacloudapi.cn/upload/session", &china_base).is_err()
    );
    assert!(validate_upload_url("https://xoutlook.cn/upload/session", &china_base).is_err());
    assert!(
        validate_upload_url(
            "https://evilpartner.microsoftonline.cn/upload/session",
            &china_base,
        )
        .is_err()
    );
    assert!(validate_upload_url("https://evilmicrosoft.com/upload/session", &global_base).is_err());
    assert!(validate_upload_url("https://eviloffice.com/upload/session", &global_base).is_err());
    assert!(validate_upload_url("https://eviloffice365.com/upload/session", &global_base).is_err());
    assert!(validate_upload_url("https://evillive.com/upload/session", &global_base).is_err());
    let evil_china_base = Url::parse("https://evilchinacloudapi.cn/v1.0").unwrap();
    let evil_global_base = Url::parse("https://evilmicrosoft.com/v1.0").unwrap();
    assert!(
        validate_upload_url(
            "https://microsoftgraph.chinacloudapi.cn/upload/session",
            &evil_china_base,
        )
        .is_err()
    );
    assert!(
        validate_upload_url(
            "https://graph.microsoft.com/upload/session",
            &evil_global_base
        )
        .is_err()
    );

    // Malformed / unencrypted / non-443 / unknown-base URLs are rejected.
    assert!(validate_upload_url("http://outlook.office.com/upload", &global_base).is_err());
    assert!(validate_upload_url("https://outlook.office.com:8443/upload", &global_base).is_err());
    assert!(validate_upload_url("https://evil.example.com/upload", &global_base).is_err());
    assert!(
        validate_upload_url("https://microsoft.com.evil.example/upload", &global_base).is_err()
    );
    assert!(
        validate_upload_url("https://user:pass@graph.microsoft.com/upload", &global_base).is_err()
    );
    let unknown_base = Url::parse("https://untrusted.example.com/v1.0").unwrap();
    assert!(
        validate_upload_url("https://graph.microsoft.com/upload/session", &unknown_base).is_err()
    );
}

#[test]
fn encode_path_segment_uses_rfc3986_percent_encoding() {
    assert_eq!(
        super::http::encode_path_segment("AAMk+1/2=3 4*5-._~"),
        "AAMk%2B1%2F2%3D3%204%2A5-._~"
    );
}

#[test]
fn graph_client_refuses_cross_origin_links() {
    let client = GraphClient::from_plan(&test_plan(
        Url::parse("https://graph.microsoft.com/v1.0").unwrap(),
    ));
    assert!(
        client
            .verify_origin(&Url::parse("https://graph.microsoft.com/v1.0/me/messages").unwrap())
            .is_ok()
    );
    assert!(
        client
            .verify_origin(&Url::parse("https://evil.example.com/v1.0/me/messages").unwrap())
            .is_err()
    );
    assert!(
        client
            .verify_origin(&Url::parse("http://graph.microsoft.com/v1.0/me/messages").unwrap())
            .is_err()
    );
    assert!(
        client
            .verify_origin(
                &Url::parse("https://graph.microsoft.com:8443/v1.0/me/messages").unwrap()
            )
            .is_err()
    );
}

#[tokio::test]
async fn folder_discovery_resolves_well_known_roles_via_batch_and_nested_children() {
    let (base, recorded) = spawn_mock_graph(|req, _base| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1.0/$batch") => MockReply::json(
            200,
            json!({
                "responses": [
                    { "id": "inbox", "status": 200, "body": { "id": "f-inbox" } },
                    { "id": "sentitems", "status": 200, "body": { "id": "f-sent" } },
                    { "id": "deleteditems", "status": 200, "body": { "id": "f-trash" } },
                    { "id": "archive", "status": 200, "body": { "id": "f-archive" } }
                ]
            }),
        ),
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders?") => MockReply::json(
            200,
            json!({
                "value": [
                    { "id": "f-inbox", "displayName": "Inbox", "childFolderCount": 1, "unreadItemCount": 3, "totalItemCount": 10 },
                    { "id": "f-sent", "displayName": "Sent Items", "childFolderCount": 0, "unreadItemCount": 0, "totalItemCount": 5 },
                    { "id": "f-trash", "displayName": "Deleted Items", "childFolderCount": 0, "unreadItemCount": 0, "totalItemCount": 2 },
                    { "id": "f-archive", "displayName": "Archive", "childFolderCount": 0, "unreadItemCount": 0, "totalItemCount": 1 }
                ]
            }),
        ),
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/childFolders") => MockReply::json(
            200,
            json!({
                "value": [
                    { "id": "f-sub", "displayName": "Receipts", "parentFolderId": "f-inbox", "childFolderCount": 0, "unreadItemCount": 1, "totalItemCount": 4 }
                ]
            }),
        ),
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base));
    let folders = client.list_folders().await.unwrap();
    assert_eq!(folders.len(), 5);
    assert_eq!(
        folders.iter().find(|f| f.id == "f-inbox").unwrap().role,
        FolderRole::Inbox
    );
    assert_eq!(
        folders.iter().find(|f| f.id == "f-sent").unwrap().role,
        FolderRole::Sent
    );
    assert_eq!(
        folders.iter().find(|f| f.id == "f-trash").unwrap().role,
        FolderRole::Trash
    );
    assert_eq!(
        folders.iter().find(|f| f.id == "f-archive").unwrap().role,
        FolderRole::Archive
    );
    let sub = folders.iter().find(|f| f.id == "f-sub").unwrap();
    assert_eq!(sub.role, FolderRole::Other);
    assert_eq!(sub.parent_id.as_deref(), Some("f-inbox"));
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.headers.get("authorization").map(String::as_str)
                == Some("Bearer test-graph-token"))
    );
}

#[tokio::test]
async fn delta_sync_handles_upserts_removed_410_reset_and_bounded_mime_streaming() {
    let (base, _recorded) = spawn_mock_graph(|req, base| match (req.method.as_str(), req.path.as_str()) {
        ("GET", p) if p.contains("/messages/delta") && p.contains("expired-token") => {
            MockReply::json(410, json!({ "error": { "code": "syncStateNotFound" } }))
        }
        ("GET", p) if p.contains("/messages/delta") && p.contains("cursor-1") => MockReply::json(
            200,
            json!({
                "value": [
                    { "id": "m-1", "@removed": { "reason": "deleted" } },
                    {
                        "id": "m-2",
                        "changeKey": "ck-2",
                        "subject": "Updated Flag",
                        "bodyPreview": "Preview text",
                        "from": { "emailAddress": { "name": "Alice", "address": "alice@example.com" } },
                        "isRead": true,
                        "flag": { "flagStatus": "flagged" }
                    }
                ],
                "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=cursor-2")
            }),
        ),
        ("GET", p) if p.contains("/messages/delta") => MockReply::json(
            200,
            json!({
                "value": [
                    {
                        "id": "m-1",
                        "changeKey": "ck-1",
                        "subject": "Hello Graph",
                        "bodyPreview": "First preview",
                        "from": { "emailAddress": { "name": "Bob", "address": "bob@example.com" } },
                        "toRecipients": [{ "emailAddress": { "address": "lin@outlook.com" } }],
                        "isRead": false,
                        "isDraft": false,
                        "hasAttachments": false,
                        "flag": { "flagStatus": "notFlagged" },
                        "internetMessageId": "<m1@example.com>"
                    }
                ],
                "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=cursor-1")
            }),
        ),
        ("GET", "/v1.0/me/messages/m-1/$value") => {
            MockReply::bytes(200, "message/rfc822", b"From: bob@example.com\r\nSubject: Hi\r\n\r\nBody!".to_vec())
        }
        ("GET", "/v1.0/me/messages/m-big/$value") => {
            MockReply::bytes(200, "message/rfc822", vec![b'x'; 2048])
        }
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base.clone()));
    let initial = client
        .fetch_delta("f-inbox", None, Some(Utc::now() - Duration::days(30)), 5)
        .await
        .unwrap();
    assert_eq!(initial.upserted.len(), 1);
    assert_eq!(initial.upserted[0].subject, "Hello Graph");
    assert_eq!(initial.upserted[0].body_preview, "First preview");
    let delta_link = initial.delta_link.as_deref().unwrap();

    let next = client
        .fetch_delta("f-inbox", Some(delta_link), None, 5)
        .await
        .unwrap();
    assert_eq!(next.removed_ids, vec!["m-1"]);
    assert_eq!(next.upserted.len(), 1);
    assert_eq!(next.upserted[0].is_read, Some(true));
    assert_eq!(next.upserted[0].is_flagged, Some(true));

    let expired_link =
        format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=expired-token");
    assert!(matches!(
        client
            .fetch_delta("f-inbox", Some(&expired_link), None, 5)
            .await,
        Err(GraphError::SyncStateInvalid)
    ));

    let raw = client
        .fetch_mime(
            "m-1",
            4096,
            &mut KeptConnection::default(),
            None,
            &mut crate::mail::MimeAttempt::default(),
        )
        .await
        .unwrap();
    assert!(raw.ends_with(b"Body!"));
    assert!(matches!(
        client
            .fetch_mime(
                "m-big",
                512,
                &mut KeptConnection::default(),
                None,
                &mut crate::mail::MimeAttempt::default()
            )
            .await,
        Err(GraphError::TooLarge)
    ));
}

#[tokio::test]
async fn small_mime_send_injects_bcc_and_runs_irreversible_barrier() {
    let (base, recorded) =
        spawn_mock_graph(
            |req, _base| match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/v1.0/me/sendMail") => MockReply::empty(202),
                _ => MockReply::empty(404),
            },
        )
        .await;

    let plan = test_plan(base);
    let mime = b"From: lin@outlook.com\r\nTo: to@example.com\r\nCc: cc@example.com\r\nSubject: Hi\r\n\r\nHello!";
    let envelope = SmtpEnvelope {
        from: "lin@outlook.com".into(),
        from_name: None,
        from_wildcard: false,
        recipients: vec![
            "to@example.com".into(),
            "cc@example.com".into(),
            "secret@example.com".into(),
        ],
        explicit_recipient_count: None,
    };
    let barrier_ran = Arc::new(Mutex::new(false));
    let barrier_flag = barrier_ran.clone();
    send_mail(&plan, &envelope, mime, async move {
        *barrier_flag.lock().unwrap() = true;
        Ok(())
    })
    .await
    .unwrap();

    assert!(*barrier_ran.lock().unwrap());
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].path, "/v1.0/me/sendMail");
    assert_eq!(
        reqs[0].headers.get("content-type").map(String::as_str),
        Some("text/plain")
    );
    let decoded = BASE64.decode(&reqs[0].body).unwrap();
    let text = String::from_utf8(decoded).unwrap();
    assert!(text.starts_with("Bcc: secret@example.com\r\n"));
}

#[tokio::test]
async fn large_attachment_send_uses_upload_session_without_authorization_and_cleans_up_on_error() {
    let (base, recorded) = spawn_mock_graph(|req, base| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1.0/me/messages") => MockReply::json(201, json!({ "id": "draft-1" })),
        ("POST", "/v1.0/me/messages/draft-1/attachments/createUploadSession") => MockReply::json(
            200,
            json!({ "uploadUrl": format!("{}/upload/session-1", base.origin().ascii_serialization()) }),
        ),
        ("PUT", "/upload/session-1") => MockReply::json(200, json!({ "nextExpectedRanges": [] })),
        ("POST", "/v1.0/me/messages/draft-1/send") => MockReply::empty(202),
        _ => MockReply::empty(404),
    })
    .await;

    // Construct a MIME message with a ~3.6 MiB attachment (> 4 MiB Base64 threshold).
    let raw_attachment = vec![b'A'; 3_600_000];
    let b64_att = BASE64.encode(&raw_attachment);
    let mime = format!(
        "From: lin@outlook.com\r\nTo: to@example.com\r\nSubject: Big\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nSee file\r\n--B\r\nContent-Type: application/octet-stream; name=\"big.bin\"\r\nContent-Disposition: attachment; filename=\"big.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64_att}\r\n--B--\r\n"
    );
    let envelope = SmtpEnvelope {
        from: "lin@outlook.com".into(),
        from_name: None,
        from_wildcard: false,
        recipients: vec!["to@example.com".into(), "bcc@example.com".into()],
        explicit_recipient_count: None,
    };
    send_mail(&test_plan(base), &envelope, mime.as_bytes(), async {
        Ok(())
    })
    .await
    .unwrap();

    {
        let reqs = recorded.lock().unwrap();
        let put_reqs: Vec<_> = reqs.iter().filter(|r| r.method == "PUT").collect();
        assert_eq!(
            put_reqs.len(),
            2,
            "3.6 MB attachment should split into two 320 KiB-aligned chunks"
        );
        for put in &put_reqs {
            assert!(
                !put.headers.contains_key("authorization"),
                "pre-authenticated uploadUrl MUST NOT receive an Authorization header"
            );
            assert!(put.headers.contains_key("content-range"));
        }
        assert!(
            reqs.iter()
                .any(|r| r.path == "/v1.0/me/messages/draft-1/send")
        );
    }

    // Verify pre-/send upload failure deletes orphan draft.
    let (fail_base, fail_recorded) = spawn_mock_graph(|req, base| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1.0/me/messages") => MockReply::json(201, json!({ "id": "draft-fail" })),
        ("POST", "/v1.0/me/messages/draft-fail/attachments/createUploadSession") => MockReply::json(
            200,
            json!({ "uploadUrl": format!("{}/upload/fail-session", base.origin().ascii_serialization()) }),
        ),
        ("PUT", "/upload/fail-session") => MockReply::empty(500),
        ("DELETE", "/v1.0/me/messages/draft-fail") => MockReply::empty(204),
        _ => MockReply::empty(404),
    })
    .await;
    assert!(
        send_mail(&test_plan(fail_base), &envelope, mime.as_bytes(), async {
            Ok(())
        })
        .await
        .is_err()
    );
    assert!(
        fail_recorded
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.method == "DELETE" && r.path == "/v1.0/me/messages/draft-fail")
    );

    // Verify oversized OpenPGP multipart/encrypted message is rejected cleanly with TooLarge.
    let big_pgp = format!(
        "From: lin@outlook.com\r\nTo: to@example.com\r\nSubject: Encrypted\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"P\"\r\n\r\n--P\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--P\r\nContent-Type: application/octet-stream\r\n\r\n{}\r\n--P--\r\n",
        "X".repeat(3_500_000)
    );
    let (pgp_base, pgp_recorded) = spawn_mock_graph(|_, _| MockReply::empty(500)).await;
    assert!(matches!(
        send_mail(&test_plan(pgp_base), &envelope, big_pgp.as_bytes(), async {
            Ok(())
        })
        .await,
        Err(GraphError::TooLarge)
    ));
    assert!(pgp_recorded.lock().unwrap().is_empty());
}

fn mock_graph_registration(base_url: &Url) -> ProviderRegistration {
    ProviderRegistration {
        id: "microsoft-personal".into(),
        client_id: "44a7bc3e-d9fd-4af9-90a6-a03b62013b40".into(),
        registration_id: "microsoft-personal-graph-v1".into(),
        mail_policy: MailEndpointPolicy::Graph {
            graph_base_url: base_url.clone(),
        },
        authorization_endpoint: Url::parse(
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        )
        .unwrap(),
        token_endpoint: Url::parse(&format!(
            "{}/oauth/token",
            base_url.origin().ascii_serialization()
        ))
        .unwrap(),
        device_authorization_endpoint: None,
        scopes: vec![
            "offline_access".into(),
            "openid".into(),
            "https://graph.microsoft.com/Mail.ReadWrite".into(),
            "https://graph.microsoft.com/Mail.Send".into(),
        ],
        resource: None,
        allowed_targets: vec![],
        redirect_path: String::new(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: true,
        requires_client_secret: false,
        omit_refresh_scope: false,
    }
}

pub(crate) fn create_test_graph_account(
    service: &mut AccountService,
    base_url: &Url,
) -> crate::accounts::types::Account {
    let reg = mock_graph_registration(base_url);
    service.trust_test_oauth_policy(&reg);
    let binding = GrantBinding {
        provider_id: reg.id.clone(),
        issuer: "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0"
            .into(),
        client_registration_id: reg.registration_id.clone(),
        client_id: reg.client_id.clone(),
        subject: "9188040d-6c67-4c5b-b112-36a304b66dad/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
        mailbox: "lin@outlook.com".into(),
        grant_id: uuid::Uuid::new_v4().to_string(),
        generation: 1,
        resource: None,
        scopes: reg.scopes.clone(),
    };
    let tokens = TokenSet {
        access_token: SecretValue::new("test-graph-token".into()),
        refresh_token: Some(SecretValue::new("test-refresh-token".into())),
        expires_at: u64::MAX / 2,
        target: None,
        scopes: reg.scopes.clone(),
        client_secret: None,
    };
    let req = create_request(
        &reg,
        "lin@outlook.com",
        RouteInput::Inherit,
        uuid::Uuid::new_v4().to_string(),
        AccountProfileInput {
            display_name: "Outlook".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            sync_window: None,
            sync_interval: None,
            offline_window: None,
        },
    );
    service
        .create_oauth(req, VerifiedAuthorization { binding, tokens }, reg)
        .unwrap()
}

#[tokio::test]
async fn graph_storage_e2ee_sync_route_update_and_writeback_round_work_end_to_end() {
    let (base, recorded) =
        spawn_mock_graph(
            |req, _base| match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/oauth/token") => MockReply::json(
                    200,
                    json!({
                        "access_token": "test-graph-token",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "refresh_token": "test-refresh-token"
                    }),
                ),
                ("PATCH", "/v1.0/me/messages/g-flag") => {
                    MockReply::json(200, json!({ "id": "g-flag" }))
                }
                ("POST", "/v1.0/me/messages/g-move/move") => {
                    MockReply::json(201, json!({ "id": "g-moved-new", "changeKey": "ck-new" }))
                }
                ("POST", "/v1.0/me/messages/g-soft-del/move") => {
                    MockReply::json(201, json!({ "id": "g-in-trash" }))
                }
                ("DELETE", "/v1.0/me/messages/g-hard-del") => MockReply::empty(404),
                _ => MockReply::empty(404),
            },
        )
        .await;

    let dir = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets).unwrap();
    let account = create_test_graph_account(&mut service, &base);
    assert_eq!(account.connection.backend(), MailBackend::Graph);
    assert!(account.can_send());
    assert!(matches!(account.connection, MailConnection::Graph { .. }));

    // Updating account route preserves graph_base_url.
    let updated = service
        .update_route(UpdateAccountRouteRequest {
            account_id: account.id.clone(),
            expected_revision: account.revision,
            route: RouteInput::Direct,
        })
        .unwrap();
    assert_eq!(updated.revision, account.revision + 1);
    let plan = service.graph_plan(&account.id).unwrap().unwrap();
    assert_eq!(plan.base_url, base);

    // E2EE sync export + apply on a second device preserves Graph connection without tokens.
    let exported = service.storage().export_synced_accounts().unwrap();
    assert_eq!(exported.len(), 1);
    assert_eq!(exported[0].0.connection.backend(), MailBackend::Graph);
    let dir2 = TempDir::new().unwrap();
    let mut service2 =
        AccountService::open(dir2.path(), Arc::new(MemorySecrets::default())).unwrap();
    service2
        .storage_mut()
        .apply_synced_account(&exported[0].0, "2026-12-15T00:00:00.000Z")
        .unwrap();
    let synced = service2.get(&account.id).unwrap();
    assert_eq!(synced.connection.backend(), MailBackend::Graph);

    // Seed folders + messages for writeback test.
    let folders = vec![
        FolderRecord {
            remote_name: "f-inbox".into(),
            parent_remote_name: None,
            name: "Inbox".into(),
            delimiter: None,
            role: FolderRole::Inbox,
            selectable: true,
            attributes: vec![],
            status: None,
        },
        FolderRecord {
            remote_name: "f-archive".into(),
            parent_remote_name: None,
            name: "Archive".into(),
            delimiter: None,
            role: FolderRole::Archive,
            selectable: true,
            attributes: vec![],
            status: None,
        },
        FolderRecord {
            remote_name: "f-trash".into(),
            parent_remote_name: None,
            name: "Deleted Items".into(),
            delimiter: None,
            role: FolderRole::Trash,
            selectable: true,
            attributes: vec![],
            status: None,
        },
    ];
    assert!(
        service
            .store_folders(&account.id, &account.mailbox_source_id, &folders)
            .unwrap()
    );
    let saved_folders = service.mail_folders(&account.id).unwrap();
    let inbox = saved_folders
        .iter()
        .find(|f| f.role == FolderRole::Inbox)
        .unwrap();
    let archive = saved_folders
        .iter()
        .find(|f| f.role == FolderRole::Archive)
        .unwrap();
    let trash = saved_folders
        .iter()
        .find(|f| f.role == FolderRole::Trash)
        .unwrap();
    let inbox_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: inbox.id.clone(),
        uid_validity: UID_VALIDITY,
    };
    let trash_target = SyncTarget {
        account_id: account.id.clone(),
        mailbox_source_id: account.mailbox_source_id.clone(),
        folder_id: trash.id.clone(),
        uid_validity: UID_VALIDITY,
    };
    service
        .ensure_generation(&inbox_target, "2026-11-01")
        .unwrap();
    service
        .ensure_generation(&trash_target, "2026-11-01")
        .unwrap();
    let assigned_inbox = service
        .graph_assign(
            &inbox_target,
            &[
                ("g-flag".into(), None),
                ("g-move".into(), None),
                ("g-soft-del".into(), None),
            ],
        )
        .unwrap()
        .unwrap();
    let assigned_trash = service
        .graph_assign(&trash_target, &[("g-hard-del".into(), None)])
        .unwrap()
        .unwrap();
    let make_record = |uid: u32, subject: &str| MessageRecord {
        uid,
        message_id_header: Some(format!("{subject}@example.com")),
        original_message_id: None,
        provider_identity: None,
        sent_identity_policy: "standard",
        in_reply_to: None,
        references_header: None,
        subject: subject.into(),
        from_name: None,
        from_address: "alice@example.com".into(),
        to_addresses: vec![],
        cc_addresses: vec![],
        reply_to_addresses: vec![],
        received_at: "2026-12-15T00:00:00.000Z".into(),
        sent_at: None,
        size: None,
        is_read: false,
        is_flagged: false,
        flags: vec![],
        has_attachment: false,
        detected_category: crate::mail::MailCategory::personal(),
        is_code_candidate: false,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
    };
    service
        .store_message_batch(
            &inbox_target,
            &[
                make_record(assigned_inbox[0].uid, "flag-msg"),
                make_record(assigned_inbox[1].uid, "move-msg"),
                make_record(assigned_inbox[2].uid, "soft-del-msg"),
            ],
            assigned_inbox[2].uid,
        )
        .unwrap();
    service
        .store_message_batch(
            &trash_target,
            &[make_record(assigned_trash[0].uid, "hard-del-msg")],
            assigned_trash[0].uid,
        )
        .unwrap();

    let id_flag = service
        .graph_message_id(&inbox_target, assigned_inbox[0].uid)
        .unwrap()
        .unwrap();
    let id_move = service
        .graph_message_id(&inbox_target, assigned_inbox[1].uid)
        .unwrap()
        .unwrap();
    let id_soft = service
        .graph_message_id(&inbox_target, assigned_inbox[2].uid)
        .unwrap()
        .unwrap();
    let id_hard = service
        .graph_message_id(&trash_target, assigned_trash[0].uid)
        .unwrap()
        .unwrap();

    service
        .set_message_flag(&id_flag, Flag::Seen, true)
        .unwrap();
    let past = Utc::now() - Duration::seconds(30);
    service
        .schedule_move(
            std::slice::from_ref(&id_move),
            &archive.id,
            crate::storage::moves::MoveMode::All,
            past,
            Duration::zero(),
        )
        .unwrap();
    service
        .schedule_deletion(
            std::slice::from_ref(&id_soft),
            false,
            past,
            Duration::zero(),
        )
        .unwrap();
    service
        .schedule_deletion(std::slice::from_ref(&id_hard), true, past, Duration::zero())
        .unwrap();

    let shared = Arc::new(Mutex::new(service));
    let outcome = crate::sync::writeback::run_round(&shared, &account.id).await;
    match outcome {
        crate::sync::writeback::RoundEnd::Done(report) => {
            assert_eq!(report.sent, 1);
            assert_eq!(report.moved, 1);
            assert_eq!(report.deleted, 2);
        }
        other => panic!("expected Done writeback round, got {other:?}"),
    }

    // Verify moved message kept its exact local message_id and moved into Archive with new Graph item_id.
    let guard = shared.lock().unwrap();
    let moved_email = guard.get_email(&id_move).unwrap();
    assert_eq!(moved_email.summary.folder_id, archive.id);
    let reqs = recorded.lock().unwrap();
    assert!(
        reqs.iter()
            .any(|r| r.method == "PATCH" && r.path == "/v1.0/me/messages/g-flag")
    );
    assert!(
        reqs.iter()
            .any(|r| r.method == "POST" && r.path == "/v1.0/me/messages/g-move/move")
    );
    assert!(
        reqs.iter()
            .any(|r| r.method == "POST" && r.path == "/v1.0/me/messages/g-soft-del/move")
    );
    assert!(
        reqs.iter()
            .any(|r| r.method == "DELETE" && r.path == "/v1.0/me/messages/g-hard-del")
    );
}

#[tokio::test]
async fn graph_client_refreshes_once_on_401_and_retries() {
    let token_calls = Arc::new(Mutex::new(0usize));
    let token_calls_ref = token_calls.clone();
    let (base, recorded) =
        spawn_mock_graph(
            move |req, _base| match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/oauth/token") => {
                    let mut n = token_calls_ref.lock().unwrap();
                    *n += 1;
                    let token = if *n == 1 {
                        "stale-token"
                    } else {
                        "refreshed-token"
                    };
                    MockReply::json(
                        200,
                        json!({
                            "access_token": token,
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "refresh_token": "rotated-refresh"
                        }),
                    )
                }
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/inbox") => {
                    let auth = req.headers.get("authorization").map(String::as_str);
                    if auth == Some("Bearer refreshed-token") {
                        MockReply::json(200, json!({ "id": "inbox-id" }))
                    } else {
                        MockReply::empty(401)
                    }
                }
                _ => MockReply::empty(404),
            },
        )
        .await;

    let mut reg = mock_graph_registration(&base);
    reg.token_endpoint = Url::parse(&format!(
        "{}/oauth/token",
        base.origin().ascii_serialization()
    ))
    .unwrap();
    let store: Arc<dyn crate::secrets::SecretStore> = Arc::new(MemorySecrets::default());
    let initial = TokenSet {
        access_token: SecretValue::new(String::new()),
        refresh_token: Some(SecretValue::new("initial-refresh".into())),
        expires_at: 0,
        target: None,
        scopes: reg.scopes.clone(),
        client_secret: None,
    };
    store
        .set("grant-401", &initial.encode_secret().unwrap())
        .unwrap();
    let manager = Arc::new(crate::auth::TokenManager::new(reg, store, "grant-401".into()).unwrap());

    let plan = GraphPlan {
        mailbox_source_id: "src-1".into(),
        base_url: base,
        credential: ProtocolCredential::ManagedOAuth2(manager),
        route: NetRoute::default(),
    };
    let client = GraphClient::from_plan(&plan);
    client.verify_inbox().await.unwrap();
    assert_eq!(
        *token_calls.lock().unwrap(),
        2,
        "initial mint + single 401 refresh"
    );
    let graph_hits = recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path.starts_with("/v1.0/me/mailFolders/inbox"))
        .count();
    assert_eq!(graph_hits, 2);
}

#[test]
fn legacy_microsoft_imap_registrations_coexist_with_graph_registrations() {
    let personal_graph = crate::providers::oauth::lookup_registration(
        "microsoft-personal",
        "microsoft-personal-graph-v1",
    )
    .expect("active personal graph registration")
    .registration();
    assert!(personal_graph.mail_policy.graph_base_url().is_some());
    assert!(personal_graph.mail_policy.imap().is_none());

    let personal_legacy =
        crate::providers::oauth::lookup_registration("microsoft-personal", "microsoft-personal-v1")
            .expect("legacy personal imap registration must remain registered")
            .registration();
    assert!(personal_legacy.mail_policy.imap().is_some());
    assert!(personal_legacy.mail_policy.graph_base_url().is_none());

    let work_legacy =
        crate::providers::oauth::lookup_registration("microsoft-work", "microsoft-work-v1")
            .expect("legacy work imap registration must remain registered")
            .registration();
    assert!(work_legacy.mail_policy.imap().is_some());
    assert!(work_legacy.mail_policy.graph_base_url().is_none());
}

#[tokio::test]
async fn multi_page_delta_coalesces_duplicates_and_prevents_ghost_resurrection() {
    let (base, _recorded) = spawn_mock_graph(|req, base| match (req.method.as_str(), req.path.as_str()) {
        ("GET", p) if p.contains("/messages/delta") && !p.contains("page=2") => MockReply::json(
            200,
            json!({
                "value": [
                    {
                        "id": "m-ephemeral",
                        "subject": "Will be deleted on page 2",
                        "receivedDateTime": "2026-12-15T01:00:00Z",
                        "isRead": false
                    },
                    {
                        "id": "m-updated",
                        "subject": "Keep my real subject",
                        "bodyPreview": "Keep my real preview",
                        "from": { "emailAddress": { "name": "Alice", "address": "alice@example.com" } },
                        "receivedDateTime": "2026-12-15T02:00:00Z",
                        "isRead": false,
                        "flag": { "flagStatus": "notFlagged" }
                    }
                ],
                "@odata.nextLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?page=2")
            }),
        ),
        ("GET", p) if p.contains("page=2") => MockReply::json(
            200,
            json!({
                "value": [
                    {
                        "id": "m-ephemeral",
                        "@removed": { "reason": "deleted" }
                    },
                    {
                        "id": "m-updated",
                        "isRead": true
                    }
                ],
                "@odata.deltaLink": format!("{base}/me/mailFolders/f-inbox/messages/delta?$deltatoken=dt-coalesced")
            }),
        ),
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base));
    let delta = client.fetch_delta("f-inbox", None, None, 5).await.unwrap();
    assert_eq!(delta.removed_ids, vec!["m-ephemeral"]);
    assert_eq!(delta.upserted.len(), 1);
    assert_eq!(delta.upserted[0].id, "m-updated");
    assert_eq!(delta.upserted[0].subject, "Keep my real subject");
    assert_eq!(delta.upserted[0].body_preview, "Keep my real preview");
    assert_eq!(
        delta.upserted[0].from.as_ref().map(|f| f.address.as_str()),
        Some("alice@example.com")
    );
    assert_eq!(delta.upserted[0].is_read, Some(true));
    assert_eq!(delta.upserted[0].is_flagged, Some(false));
}

#[tokio::test]
async fn batch_folder_role_throttling_fails_instead_of_demoting_inbox_and_get_retries_429() {
    // 1. `$batch` sub-response 429 must fail `list_folders` rather than demoting Inbox to Other.
    let (batch_base, _) =
        spawn_mock_graph(|req, _| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/v1.0/$batch") => MockReply::json(
                200,
                json!({
                    "responses": [
                        { "id": "inbox", "status": 429, "body": {} },
                        { "id": "archive", "status": 404, "body": {} }
                    ]
                }),
            ),
            _ => MockReply::empty(404),
        })
        .await;
    let batch_client = GraphClient::from_plan(&test_plan(batch_base));
    assert!(matches!(
        batch_client.list_folders().await,
        Err(GraphError::RateLimited)
    ));

    // 2. Idempotent GET retries bounded 429 responses cleanly.
    let attempts = Arc::new(Mutex::new(0usize));
    let attempts_ref = attempts.clone();
    let (retry_base, _) = spawn_mock_graph(move |req, _| {
        if req.method == "GET" && req.path.starts_with("/v1.0/me/mailFolders/inbox") {
            let mut n = attempts_ref.lock().unwrap();
            *n += 1;
            if *n == 1 {
                MockReply::empty(429)
            } else {
                MockReply::json(200, json!({ "id": "inbox-ok" }))
            }
        } else {
            MockReply::empty(404)
        }
    })
    .await;
    let retry_client = GraphClient::from_plan(&test_plan(retry_base));
    retry_client.verify_inbox().await.unwrap();
    assert_eq!(*attempts.lock().unwrap(), 2);
}

#[tokio::test]
async fn folder_crud_rescue_and_batch_empty_work_end_to_end() {
    let items_in_work = Arc::new(Mutex::new(vec!["m-1".to_owned(), "m-2".to_owned()]));
    let items_in_trash = Arc::new(Mutex::new(vec![
        "t-1".to_owned(),
        "t-2".to_owned(),
        "t-3".to_owned(),
    ]));
    let work_ref = items_in_work.clone();
    let trash_ref = items_in_trash.clone();
    let (base, recorded) = spawn_mock_graph(move |req, _| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/v1.0/me/mailFolders") => {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            if body["displayName"] == "Duplicate" {
                MockReply::json(409, json!({ "error": { "code": "ErrorFolderExists" } }))
            } else {
                MockReply::json(201, json!({ "id": "f-created" }))
            }
        }
        ("POST", "/v1.0/me/mailFolders/f-created/childFolders") => {
            MockReply::json(201, json!({ "id": "f-child" }))
        }
        ("PATCH", "/v1.0/me/mailFolders/f-created") => {
            MockReply::json(200, json!({ "id": "f-created", "displayName": "Renamed" }))
        }
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-created/messages") => {
            let list: Vec<_> = work_ref
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({ "id": id }))
                .collect();
            MockReply::json(200, json!({ "value": list }))
        }
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-trash/messages") => {
            let list: Vec<_> = trash_ref
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({ "id": id }))
                .collect();
            MockReply::json(200, json!({ "value": list }))
        }
        ("POST", "/v1.0/$batch") => {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let requests = body["requests"].as_array().unwrap();
            let mut responses = Vec::new();
            for sub in requests {
                let id = sub["id"].as_str().unwrap();
                let method = sub["method"].as_str().unwrap();
                let url = sub["url"].as_str().unwrap();
                if method == "POST" && url.ends_with("/move") {
                    work_ref.lock().unwrap().clear();
                    responses.push(json!({ "id": id, "status": 201, "body": { "id": format!("moved-{id}") } }));
                } else if method == "DELETE" {
                    trash_ref.lock().unwrap().clear();
                    responses.push(json!({ "id": id, "status": 204 }));
                }
            }
            MockReply::json(200, json!({ "responses": responses }))
        }
        ("DELETE", "/v1.0/me/mailFolders/f-created") => MockReply::empty(204),
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base));
    let created = client.create_folder(None, "Work").await.unwrap();
    assert_eq!(created, "f-created");
    assert!(matches!(
        client.create_folder(None, "Duplicate").await,
        Err(GraphError::FolderAlreadyExists)
    ));
    let child = client
        .create_folder(Some("f-created"), "Sub")
        .await
        .unwrap();
    assert_eq!(child, "f-child");
    client.rename_folder("f-created", "Renamed").await.unwrap();

    let moved = client
        .rescue_folder_messages_to_trash("f-created", "f-trash")
        .await
        .unwrap();
    assert_eq!(moved, 2);
    client.delete_folder_permanent("f-created").await.unwrap();

    let emptied = client.empty_folder("f-trash").await.unwrap();
    assert_eq!(emptied, 3);

    let log = recorded.lock().unwrap();
    assert!(
        log.iter()
            .any(|r| r.method == "PATCH" && r.path == "/v1.0/me/mailFolders/f-created")
    );
    assert!(
        log.iter()
            .any(|r| r.method == "DELETE" && r.path == "/v1.0/me/mailFolders/f-created")
    );
}

#[tokio::test]
async fn delete_folder_tree_to_trash_rescues_unsynced_server_children_and_retries_batch_429() {
    let root_msgs = Arc::new(Mutex::new(vec!["m-root".to_owned()]));
    let child_msgs = Arc::new(Mutex::new(vec!["m-unsynced-child".to_owned()]));
    let batch_attempts = Arc::new(Mutex::new(0usize));
    let deleted_order = Arc::new(Mutex::new(Vec::<String>::new()));

    let root_ref = root_msgs.clone();
    let child_ref = child_msgs.clone();
    let attempts_ref = batch_attempts.clone();
    let deleted_ref = deleted_order.clone();

    let (base, _) = spawn_mock_graph(move |req, _| match (req.method.as_str(), req.path.as_str()) {
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-root/childFolders") => {
            MockReply::json(
                200,
                json!({
                    "value": [
                        {
                            "id": "f-unsynced-child",
                            "displayName": "UnsyncedChild",
                            "parentFolderId": "f-root",
                            "childFolderCount": 0,
                            "unreadItemCount": 1,
                            "totalItemCount": 1
                        }
                    ]
                }),
            )
        }
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-unsynced-child/messages") => {
            let list: Vec<_> = child_ref
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({ "id": id }))
                .collect();
            MockReply::json(200, json!({ "value": list }))
        }
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-root/messages") => {
            let list: Vec<_> = root_ref
                .lock()
                .unwrap()
                .iter()
                .map(|id| json!({ "id": id }))
                .collect();
            MockReply::json(200, json!({ "value": list }))
        }
        ("POST", "/v1.0/$batch") => {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            let requests = body["requests"].as_array().unwrap();
            let mut n = attempts_ref.lock().unwrap();
            *n += 1;
            let attempt = *n;
            let mut responses = Vec::new();
            for sub in requests {
                let id = sub["id"].as_str().unwrap();
                let url = sub["url"].as_str().unwrap();
                if attempt == 1 && url.contains("m-unsynced-child") {
                    responses.push(json!({
                        "id": id,
                        "status": 429,
                        "headers": { "Retry-After": "0" }
                    }));
                } else {
                    if url.contains("m-unsynced-child") {
                        child_ref.lock().unwrap().clear();
                    }
                    if url.contains("m-root") {
                        root_ref.lock().unwrap().clear();
                    }
                    responses.push(json!({ "id": id, "status": 201, "body": { "id": format!("moved-{id}") } }));
                }
            }
            MockReply::json(200, json!({ "responses": responses }))
        }
        ("DELETE", "/v1.0/me/mailFolders/f-unsynced-child") => {
            deleted_ref.lock().unwrap().push("f-unsynced-child".to_owned());
            MockReply::empty(204)
        }
        ("DELETE", "/v1.0/me/mailFolders/f-root") => {
            deleted_ref.lock().unwrap().push("f-root".to_owned());
            MockReply::empty(204)
        }
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base));
    // Local SQLite only knew about `f-root`; `f-unsynced-child` exists only on the server.
    let moved = client
        .delete_folder_tree_to_trash("f-root", "f-trash")
        .await
        .unwrap();
    assert_eq!(moved, 2);
    assert!(child_msgs.lock().unwrap().is_empty());
    assert!(root_msgs.lock().unwrap().is_empty());
    assert_eq!(
        *deleted_order.lock().unwrap(),
        vec!["f-unsynced-child".to_owned(), "f-root".to_owned()]
    );
    assert!(*batch_attempts.lock().unwrap() >= 3);
}

/// Mail queued on a Graph account must leave through the send worker. A Graph
/// account has no SMTP endpoint; the worker's sign-in precheck once asked for
/// an SMTP plan anyway, so every message stayed queued as "Waiting to send".
#[tokio::test(flavor = "multi_thread")]
async fn queued_mail_on_a_graph_account_is_sent_by_the_worker() {
    use crate::send::types::{Caller, OutboxState, QueueSendRequest};

    let (base, recorded) =
        spawn_mock_graph(
            |req, _base| match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/oauth/token") => MockReply::json(
                    200,
                    json!({
                        "access_token": "test-graph-token",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "refresh_token": "test-refresh-token"
                    }),
                ),
                ("POST", "/v1.0/me/sendMail") => MockReply::empty(202),
                _ => MockReply::empty(404),
            },
        )
        .await;
    let dir = TempDir::new().unwrap();
    let core = crate::app::MailxCore::open_with(
        dir.path(),
        Arc::new(MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::events::CoreEvent| {}),
        crate::send::SendConfig::default(),
    )
    .unwrap();
    let account = create_test_graph_account(&mut core.accounts().unwrap(), &base);
    let draft = core
        .draft_create(
            serde_json::from_value(json!({
                "accountId": account.id,
                "to": [{"name": null, "address": "to@example.com"}],
                "cc": [], "bcc": [], "subject": "Hi", "bodyHtml": "Hello",
                "clientMutationId": uuid::Uuid::new_v4().to_string(),
            }))
            .unwrap(),
            "",
        )
        .unwrap();
    let item = core
        .queue_send(
            Caller::Composer,
            QueueSendRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            0,
        )
        .unwrap();

    let mut current = core.outbox_read(&item.id).unwrap();
    for _ in 0..500 {
        if !matches!(current.state, OutboxState::Queued | OutboxState::Sending) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        current = core.outbox_read(&item.id).unwrap();
    }
    assert_eq!(current.state, OutboxState::Accepted, "{current:?}");
    assert_eq!(current.attempts, 1);
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.method == "POST" && r.path == "/v1.0/me/sendMail")
    );
}

#[tokio::test]
async fn fetch_filtered_messages_paginates_deduplicates_detects_cap_and_verifies_origin() {
    let (base, recorded) = spawn_mock_graph(|req, base| match (req.method.as_str(), req.path.as_str()) {
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-inbox/messages?") && !p.contains("page=2") => {
            MockReply::json(
                200,
                json!({
                    "@odata.count": 4,
                    "value": [
                        { "id": "m-1", "subject": "One", "isRead": false },
                        { "id": "m-2", "subject": "Two", "isRead": false }
                    ],
                    "@odata.nextLink": format!("{base}/me/mailFolders/f-inbox/messages?page=2")
                }),
            )
        }
        ("GET", p) if p.contains("/f-inbox/messages?page=2") => MockReply::json(
            200,
            json!({
                "value": [
                    { "id": "m-2", "subject": "Two dup", "isRead": false },
                    { "id": "m-3", "subject": "Three", "isRead": false }
                ]
            }),
        ),
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-capped/messages?") => MockReply::json(
            200,
            json!({
                "@odata.count": 7,
                "value": [
                    { "id": "c-1", "subject": "One", "isRead": false },
                    { "id": "c-2", "subject": "Two", "isRead": false }
                ],
                "@odata.nextLink": format!("{base}/me/mailFolders/f-capped/messages?page=2")
            }),
        ),
        ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-evil/messages?") => MockReply::json(
            200,
            json!({
                "value": [{ "id": "e-1", "subject": "One", "isRead": false }],
                "@odata.nextLink": "https://evil.example.com/v1.0/me/mailFolders/f-evil/messages?page=2"
            }),
        ),
        _ => MockReply::empty(404),
    })
    .await;

    let client = GraphClient::from_plan(&test_plan(base));
    let full = client
        .fetch_filtered_messages("f-inbox", GraphMessageFilter::Unread, 10)
        .await
        .unwrap()
        .unwrap();
    assert!(!full.capped);
    assert_eq!(full.total_count, Some(4));
    assert_eq!(
        full.messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        vec!["m-1", "m-2", "m-3"]
    );
    // Primary query puts `receivedDateTime` before `isRead` to avoid Exchange `InefficientFilter`.
    let first_path = recorded.lock().unwrap()[0].path.clone();
    assert!(
        first_path.contains("receivedDateTime+ge+1900-01-01T00%3A00%3A00Z+and+isRead+eq+false")
            || first_path.contains(
                "receivedDateTime%20ge%201900-01-01T00%3A00%3A00Z%20and%20isRead%20eq%20false"
            ),
        "unexpected primary filter path: {first_path}"
    );
    assert!(
        first_path.contains("%24orderby=receivedDateTime+desc")
            || first_path.contains("$orderby=receivedDateTime+desc")
            || first_path.contains("orderby=receivedDateTime")
    );
    assert!(first_path.contains("count=true"));

    let capped = client
        .fetch_filtered_messages("f-capped", GraphMessageFilter::Unread, 2)
        .await
        .unwrap()
        .unwrap();
    assert!(capped.capped);
    assert_eq!(capped.total_count, Some(7));
    assert_eq!(capped.messages.len(), 2);

    assert!(matches!(
        client
            .fetch_filtered_messages("f-evil", GraphMessageFilter::Unread, 10)
            .await,
        Err(GraphError::Protocol)
    ));
}

#[tokio::test]
async fn fetch_filtered_messages_falls_back_on_inefficient_filter_and_degrades_on_rejection() {
    let (base, recorded) =
        spawn_mock_graph(|req, _| match (req.method.as_str(), req.path.as_str()) {
            ("GET", p)
                if p.starts_with("/v1.0/me/mailFolders/f-fallback/messages?")
                    && p.contains("orderby") =>
            {
                MockReply::json(
                    400,
                    json!({ "error": { "code": "InefficientFilter", "message": "Too complex" } }),
                )
            }
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-fallback/messages?") => {
                MockReply::json(
                    200,
                    json!({
                        "value": [
                            {
                                "id": "m-star",
                                "subject": "Starred fallback",
                                "isRead": true,
                                "flag": { "flagStatus": "flagged" }
                            }
                        ]
                    }),
                )
            }
            ("GET", p) if p.starts_with("/v1.0/me/mailFolders/f-refused/messages?") => {
                MockReply::json(
                    400,
                    json!({ "error": { "code": "ErrorInvalidUrlQueryFilter" } }),
                )
            }
            _ => MockReply::empty(404),
        })
        .await;

    let client = GraphClient::from_plan(&test_plan(base));
    let fallback = client
        .fetch_filtered_messages("f-fallback", GraphMessageFilter::Flagged, 50)
        .await
        .unwrap()
        .unwrap();
    assert!(!fallback.capped);
    assert_eq!(fallback.messages.len(), 1);
    assert_eq!(fallback.messages[0].id, "m-star");
    assert_eq!(fallback.messages[0].is_flagged, Some(true));
    assert_eq!(recorded.lock().unwrap().len(), 2);

    let degraded = client
        .fetch_filtered_messages("f-refused", GraphMessageFilter::Unread, 50)
        .await
        .unwrap();
    assert!(degraded.is_none());
}

#[tokio::test]
async fn move_check_reads_location_and_version_for_the_exact_identifier() {
    let (base, requests) = spawn_mock_graph(|r, _| {
        assert_eq!(r.method, "GET");
        assert!(r.path.ends_with("?$select=id,parentFolderId,changeKey"));
        if r.path.contains("gone") {
            MockReply::empty(404)
        } else {
            MockReply::json(
                200,
                json!({"id":"id/one","parentFolderId":"work","changeKey":"version"}),
            )
        }
    })
    .await;
    let client = GraphClient::from_plan(&test_plan(base));
    assert_eq!(
        client.item_parent("id/one").await.unwrap(),
        Some(("work".into(), Some("version".into())))
    );
    assert!(matches!(
        client.item_parent("wrong").await,
        Err(GraphError::Protocol)
    ));
    assert_eq!(client.item_parent("gone").await.unwrap(), None);
    assert_eq!(requests.lock().unwrap().len(), 3);
}
