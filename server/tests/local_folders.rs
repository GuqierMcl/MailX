//! End-to-end HTTP integration tests for web local folder import/export,
//! streaming mbox export, instance isolation, and upload boundary guards.

use std::path::Path;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use http::{Method, Request, StatusCode, header};
use mailx_core::MAX_IMPORT_FILES;
use mailx_server::config::ServerConfig;
use mailx_server::state::AppState;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

#[path = "../src/test_support.rs"]
mod test_support;

const TEST_ORIGIN: &str = "https://mail.example.test";
const MAX_UPLOAD_BODY_BYTES: usize = 64 * 1024 * 1024;

struct Session {
    cookie: String,
    csrf: String,
    instance_id: Uuid,
}

struct Harness {
    app: Router,
    data: TempDir,
}

impl Harness {
    fn new() -> Self {
        Self::with_exports(None)
    }

    fn with_exports(root: Option<&Path>) -> Self {
        let data = test_support::instance_dir();
        let dir = data.path().to_string_lossy().into_owned();
        let cfg = ServerConfig::from_lookup(move |k| match k {
            "MAILX_EXPORT_DIR" => root.map(|path| path.to_string_lossy().into_owned()),
            "MAILX_DATA_DIR" => Some(dir.clone()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            _ => None,
        })
        .expect("test configuration is valid");
        let state = AppState::new(cfg).expect("app state opens");
        let app = mailx_server::api::router(state);
        Self { app, data }
    }

    async fn register_owner(&self) -> Session {
        let response = self
            .send(request_json(
                Method::POST,
                "/api/v1/auth/local/setup",
                None,
                Some(json!({
                    "email": "owner@example.test",
                    "password": "correct horse battery",
                })),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split_once(';')
            .expect("session cookie has attributes")
            .0
            .to_owned();
        let setup = body_json(response).await;
        let session = &setup["data"]["session"];
        assert_eq!(session["owner"]["email"], "owner@example.test");
        assert_eq!(session["owner"]["totpEnabled"], false);
        assert_eq!(session["loginMethod"], "local");
        let instance_id = Uuid::parse_str(session["instanceId"].as_str().unwrap()).unwrap();
        let csrf = session["csrfToken"]
            .as_str()
            .expect("setup returns the session CSRF token")
            .to_owned();
        self.wait_for_ready().await;
        Session {
            cookie,
            csrf,
            instance_id,
        }
    }

    async fn wait_for_ready(&self) {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let response = self
                    .send(request_json(Method::GET, "/api/v1/readyz", None, None))
                    .await;
                if response.status() == StatusCode::OK {
                    assert_eq!(body_json(response).await["status"], "ready");
                    return;
                }
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("registered mailbox becomes ready");
    }

    async fn send(&self, req: Request<Body>) -> Response {
        self.app.clone().oneshot(req).await.expect("router answers")
    }
}

fn request_json(
    method: Method,
    uri: &str,
    session: Option<&Session>,
    payload: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "mail.example.test")
        .header(header::ORIGIN, TEST_ORIGIN);
    if let Some(session) = session {
        builder = builder
            .header(header::COOKIE, &session.cookie)
            .header("x-csrf-token", &session.csrf);
    }
    let body = if let Some(val) = payload {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&val).unwrap())
    } else {
        Body::empty()
    };
    builder.body(body).unwrap()
}

fn multipart_request(
    uri: &str,
    session: Option<&Session>,
    parts: &[(&str, &[u8])],
) -> Request<Body> {
    let boundary = "----mailx-test-boundary";
    let mut body = Vec::new();
    for (filename, content) in parts {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, "mail.example.test")
        .header(header::ORIGIN, TEST_ORIGIN)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        );
    if let Some(session) = session {
        builder = builder
            .header(header::COOKIE, &session.cookie)
            .header("x-csrf-token", &session.csrf);
    }
    builder.body(Body::from(body)).unwrap()
}

async fn body_bytes(resp: Response) -> Vec<u8> {
    axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

async fn body_json(resp: Response) -> Value {
    serde_json::from_slice(&body_bytes(resp).await).unwrap()
}

fn assert_no_leftover_import_temp_dirs(data_dir: &Path, id: Uuid) {
    let mail_dir = data_dir.join("mail");
    assert!(mail_dir.join(mailx_core::bound_database_name(id)).is_file());
    for item in std::fs::read_dir(mail_dir).expect("mail directory is readable") {
        let name = item.unwrap().file_name();
        assert!(
            !name.to_string_lossy().starts_with(".local-import-"),
            "leftover import temp dir: {name:?}"
        );
    }
}

async fn create_local_folder(harness: &Harness, session: &Session, name: &str) -> String {
    let created = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_create_local",
                Some(session),
                Some(json!({ "name": name })),
            ))
            .await,
    )
    .await;
    assert_eq!(created["ok"], true, "{created}");
    created["data"]["id"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_local_folder_routes_are_rejected() {
    let harness = Harness::new();

    let unauth_import = harness
        .send(multipart_request(
            "/api/v1/folders/f1/import",
            None,
            &[("sample.eml", b"Subject: Nope\r\n\r\nhi")],
        ))
        .await;
    assert_eq!(unauth_import.status(), StatusCode::UNAUTHORIZED);

    let unauth_export_msg = harness
        .send(request_json(
            Method::GET,
            "/api/v1/emails/e1/export",
            None,
            None,
        ))
        .await;
    assert_eq!(unauth_export_msg.status(), StatusCode::UNAUTHORIZED);

    let unauth_export_folder = harness
        .send(request_json(
            Method::GET,
            "/api/v1/folders/f1/export",
            None,
            None,
        ))
        .await;
    assert_eq!(unauth_export_folder.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_folders_round_trip_sanitizes_paths_streams_export_and_cleans_temp_dirs() {
    let harness = Harness::new();
    let session = harness.register_owner().await;
    let folder_id = create_local_folder(&harness, &session, "Local Archive").await;

    let renamed = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_rename_local",
                Some(&session),
                Some(json!({ "folderId": folder_id, "name": "Receipts" })),
            ))
            .await,
    )
    .await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    assert_eq!(renamed["data"]["name"], "Receipts");

    // Empty local folder still streams cleanly as 200 OK empty mbox.
    let empty_export = harness
        .send(request_json(
            Method::GET,
            &format!("/api/v1/folders/{folder_id}/export"),
            Some(&session),
            None,
        ))
        .await;
    assert_eq!(empty_export.status(), StatusCode::OK);
    assert!(body_bytes(empty_export).await.is_empty());

    // Adversarial path-traversal filename is safely stripped and imported.
    let eml = b"From: sender@example.test\r\nSubject: Web Local Import\r\nMessage-ID: <web-import-1@example.test>\r\n\r\nHello web local archive!";
    let import_resp = harness
        .send(multipart_request(
            &format!("/api/v1/folders/{folder_id}/import"),
            Some(&session),
            &[("../../evil/sample.eml", eml)],
        ))
        .await;
    assert_eq!(import_resp.status(), StatusCode::OK);
    let import_json = body_json(import_resp).await;
    assert_eq!(import_json["ok"], true, "{import_json}");
    assert_eq!(import_json["data"]["imported"], 1);
    let batch_id = import_json["data"]["batchId"].as_str().unwrap().to_owned();
    assert_no_leftover_import_temp_dirs(harness.data.path(), session.instance_id);

    let listed = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/emails_list",
                Some(&session),
                Some(json!({ "query": { "folderId": folder_id } })),
            ))
            .await,
    )
    .await;
    let email_id = listed["data"]["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Export single message as `.eml`.
    let exported_msg = harness
        .send(request_json(
            Method::GET,
            &format!("/api/v1/emails/{email_id}/export"),
            Some(&session),
            None,
        ))
        .await;
    assert_eq!(exported_msg.status(), StatusCode::OK);
    assert_eq!(
        exported_msg
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("message/rfc822")
    );
    let msg_disposition = exported_msg
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(msg_disposition.contains(".eml\""), "{msg_disposition}");
    assert_eq!(body_bytes(exported_msg).await, eml);

    // Stream export of local folder as `.mbox`.
    let exported_folder = harness
        .send(request_json(
            Method::GET,
            &format!("/api/v1/folders/{folder_id}/export"),
            Some(&session),
            None,
        ))
        .await;
    assert_eq!(exported_folder.status(), StatusCode::OK);
    assert_eq!(
        exported_folder
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/mbox")
    );
    let folder_disposition = exported_folder
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(
        folder_disposition.contains(".mbox\""),
        "{folder_disposition}"
    );
    let mbox_text = String::from_utf8(body_bytes(exported_folder).await).unwrap();
    assert!(
        mbox_text.contains("From sender@example.test "),
        "{mbox_text}"
    );
    assert!(
        mbox_text.contains("Hello web local archive!"),
        "{mbox_text}"
    );

    // Undo import and delete local folder cleanly.
    let undone = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/local_import_undo",
                Some(&session),
                Some(json!({ "batchId": batch_id })),
            ))
            .await,
    )
    .await;
    assert_eq!(undone["ok"], true, "{undone}");
    assert_eq!(undone["data"], 1);

    let deleted = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_delete_local",
                Some(&session),
                Some(json!({ "folderId": folder_id })),
            ))
            .await,
    )
    .await;
    assert_eq!(deleted["ok"], true, "{deleted}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_folders_import_handles_mbox_uploads_and_streams_multiple_messages() {
    let harness = Harness::new();
    let owner = harness.register_owner().await;
    let folder_id = create_local_folder(&harness, &owner, "Mbox Archive").await;

    let mbox = concat!(
        "From alpha@example.test Thu Jan  1 00:00:00 2026\r\n",
        "From: alpha@example.test\r\n",
        "Subject: First Mbox Message\r\n",
        "Message-ID: <mbox-1@example.test>\r\n",
        "\r\n",
        "First message body.\r\n",
        "\r\n",
        "From beta@example.test Thu Jan  1 00:01:00 2026\r\n",
        "From: beta@example.test\r\n",
        "Subject: Second Mbox Message\r\n",
        "Message-ID: <mbox-2@example.test>\r\n",
        "\r\n",
        ">From quoted line stays lossless.\r\n",
    );

    let resp = harness
        .send(multipart_request(
            &format!("/api/v1/folders/{folder_id}/import"),
            Some(&owner),
            &[("sub/nested/archive.mbox", mbox.as_bytes())],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = body_json(resp).await;
    assert_eq!(payload["ok"], true, "{payload}");
    assert_eq!(payload["data"]["imported"], 2);
    assert_no_leftover_import_temp_dirs(harness.data.path(), owner.instance_id);

    let exported = harness
        .send(request_json(
            Method::GET,
            &format!("/api/v1/folders/{folder_id}/export"),
            Some(&owner),
            None,
        ))
        .await;
    assert_eq!(exported.status(), StatusCode::OK);
    let exported_text = String::from_utf8(body_bytes(exported).await).unwrap();
    assert!(
        exported_text.contains("First message body."),
        "{exported_text}"
    );
    assert!(
        exported_text.contains("quoted line stays lossless."),
        "{exported_text}"
    );
    assert!(
        exported_text.contains("From alpha@example.test "),
        "{exported_text}"
    );
    assert!(
        exported_text.contains("From beta@example.test "),
        "{exported_text}"
    );

    // Shared RPC `folders_export_mbox` prepares and reports `ready` for streaming download,
    // `folders_transfer_cancel` accepts canonical UUIDs, and `folders_backup_to_local`
    // rejects local-container folders.
    let rpc_export = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_export_mbox",
                Some(&owner),
                Some(json!({ "folderId": folder_id })),
            ))
            .await,
    )
    .await;
    assert_eq!(rpc_export["ok"], true, "{rpc_export}");
    assert_eq!(rpc_export["data"]["status"], "ready", "{rpc_export}");
    assert_eq!(rpc_export["data"]["exportedCount"], 2, "{rpc_export}");

    let rpc_backup = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_backup_to_local",
                Some(&owner),
                Some(json!({ "folderId": folder_id })),
            ))
            .await,
    )
    .await;
    assert_eq!(rpc_backup["ok"], false, "{rpc_backup}");
    assert_eq!(rpc_backup["error"]["code"], "unsupported", "{rpc_backup}");

    let cancel_job = uuid::Uuid::new_v4().to_string();
    let rpc_cancel = body_json(
        harness
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_transfer_cancel",
                Some(&owner),
                Some(json!({ "jobId": cancel_job })),
            ))
            .await,
    )
    .await;
    assert_eq!(rpc_cancel["ok"], true, "{rpc_cancel}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_folders_and_messages_are_private_to_their_instance() {
    let source = Harness::new();
    let other = Harness::new();
    let owner = source.register_owner().await;
    let other_owner = other.register_owner().await;
    assert_ne!(owner.instance_id, other_owner.instance_id);
    let folder_id = create_local_folder(&source, &owner, "Private Folder").await;
    let eml = b"From: iso@example.test\r\nSubject: Private Msg\r\nMessage-ID: <iso-1@example.test>\r\n\r\nSecret body";
    let imported = body_json(
        source
            .send(multipart_request(
                &format!("/api/v1/folders/{folder_id}/import"),
                Some(&owner),
                &[("private.eml", eml)],
            ))
            .await,
    )
    .await;
    assert_eq!(imported["data"]["imported"], 1);

    let listed = body_json(
        source
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/emails_list",
                Some(&owner),
                Some(json!({ "query": { "folderId": folder_id } })),
            ))
            .await,
    )
    .await;
    let email_id = listed["data"]["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Both instances use the same owner email and have independent storage.
    let export_folder = other
        .send(request_json(
            Method::GET,
            &format!("/api/v1/folders/{folder_id}/export"),
            Some(&other_owner),
            None,
        ))
        .await;
    assert_eq!(export_folder.status(), StatusCode::NOT_FOUND);
    let folder_error = body_json(export_folder).await;
    assert_eq!(folder_error["error"]["code"], "notFound", "{folder_error}");

    let export_email = other
        .send(request_json(
            Method::GET,
            &format!("/api/v1/emails/{email_id}/export"),
            Some(&other_owner),
            None,
        ))
        .await;
    assert_eq!(export_email.status(), StatusCode::NOT_FOUND);
    let email_error = body_json(export_email).await;
    assert_eq!(email_error["error"]["code"], "notFound", "{email_error}");

    let import = other
        .send(multipart_request(
            &format!("/api/v1/folders/{folder_id}/import"),
            Some(&other_owner),
            &[("intrude.eml", eml)],
        ))
        .await;
    assert_eq!(import.status(), StatusCode::NOT_FOUND);
    assert_no_leftover_import_temp_dirs(other.data.path(), other_owner.instance_id);

    let delete = body_json(
        other
            .send(request_json(
                Method::POST,
                "/api/v1/rpc/folders_delete_local",
                Some(&other_owner),
                Some(json!({ "folderId": folder_id })),
            ))
            .await,
    )
    .await;
    assert_eq!(delete["ok"], false, "{delete}");
    assert_eq!(delete["error"]["code"], "notFound", "{delete}");

    let original = source
        .send(request_json(
            Method::GET,
            &format!("/api/v1/emails/{email_id}/export"),
            Some(&owner),
            None,
        ))
        .await;
    assert_eq!(original.status(), StatusCode::OK);
    assert_eq!(body_bytes(original).await, eml);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_folders_import_rejects_too_many_files_and_cleans_temp_dirs() {
    let harness = Harness::new();
    let owner = harness.register_owner().await;
    let folder_id = create_local_folder(&harness, &owner, "Limit Test").await;

    let names: Vec<String> = (0..=MAX_IMPORT_FILES)
        .map(|i| format!("msg-{i}.eml"))
        .collect();
    let sample = b"Subject: Too Many\r\n\r\nhi";
    let parts: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &sample[..])).collect();

    let resp = harness
        .send(multipart_request(
            &format!("/api/v1/folders/{folder_id}/import"),
            Some(&owner),
            &parts,
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let json = body_json(resp).await;
    assert_eq!(json["error"]["code"], "validation", "{json}");
    assert_no_leftover_import_temp_dirs(harness.data.path(), owner.instance_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_folders_import_rejects_oversized_upload_and_cleans_temp_dirs() {
    let harness = Harness::new();
    let owner = harness.register_owner().await;
    let folder_id = create_local_folder(&harness, &owner, "Size Test").await;

    let oversized = vec![b'a'; MAX_UPLOAD_BODY_BYTES + 1024];
    let resp = harness
        .send(multipart_request(
            &format!("/api/v1/folders/{folder_id}/import"),
            Some(&owner),
            &[("huge.eml", &oversized)],
        ))
        .await;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_no_leftover_import_temp_dirs(harness.data.path(), owner.instance_id);

    // Malformed multipart also cleans up its staging directory.
    let malformed = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/folders/{folder_id}/import"))
        .header(header::HOST, "mail.example.test")
        .header(header::ORIGIN, TEST_ORIGIN)
        .header(header::COOKIE, &owner.cookie)
        .header("x-csrf-token", &owner.csrf)
        .header(
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=----broken-boundary",
        )
        .body(Body::from("not a valid multipart payload"))
        .unwrap();
    let malformed_resp = harness.send(malformed).await;
    assert_eq!(malformed_resp.status(), StatusCode::BAD_REQUEST);
    assert_no_leftover_import_temp_dirs(harness.data.path(), owner.instance_id);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn attachment_export_boundaries() {
    let root = test_support::instance_dir();
    let harness = Harness::with_exports(Some(root.path()));
    let settings = "/api/v1/attachment-exports/settings";
    let directories = "/api/v1/attachment-exports/directories";
    assert_eq!(
        harness
            .send(request_json(Method::GET, settings, None, None))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let session = harness.register_owner().await;
    let get = || request_json(Method::GET, settings, Some(&session), None);
    let initial = body_json(harness.send(get()).await).await;
    assert_eq!(initial["data"]["mounted"], true);
    assert_eq!(initial["data"]["settings"]["enabled"], false);
    let create = |name: &str| {
        request_json(
            Method::POST,
            directories,
            Some(&session),
            Some(json!({"parent":"","name":name})),
        )
    };
    let mut denied = create("office");
    denied.headers_mut().remove("x-csrf-token");
    assert_eq!(harness.send(denied).await.status(), StatusCode::FORBIDDEN);
    let mut foreign = create("office");
    foreign
        .headers_mut()
        .insert(header::ORIGIN, "https://other.test".parse().unwrap());
    assert_eq!(harness.send(foreign).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        harness.send(create("../bad")).await.status(),
        StatusCode::BAD_REQUEST
    );
    let created = body_json(harness.send(create("office")).await).await;
    let save = || {
        request_json(
            Method::PATCH,
            settings,
            Some(&session),
            Some(
                json!({"revision":0,"enabled":true,"independent":false,"folder":created["data"]["id"]}),
            ),
        )
    };
    let response = harness.send(save()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(harness.send(save()).await.status(), StatusCode::CONFLICT);
    std::fs::rename(root.path().join("office"), root.path().join("retired")).unwrap();
    std::fs::create_dir(root.path().join("office")).unwrap();
    assert_eq!(
        body_json(harness.send(get()).await).await["data"]["problem"],
        "changed"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod exports {
    mod recovery;
    use super::*;
    use std::os::unix::fs::MetadataExt;
    async fn call(
        h: &Harness,
        s: &Session,
        method: Method,
        path: &str,
        payload: Option<Value>,
    ) -> Value {
        let r = h
            .send(request_json(
                method,
                &format!("/api/v1/attachment-exports/{path}"),
                Some(s),
                payload,
            ))
            .await;
        let result = body_json(r).await;
        assert_eq!(result["ok"], true, "{path} {result}");
        result["data"].clone()
    }
    async fn folder(h: &Harness, s: &Session, name: &str) -> Value {
        call(
            h,
            s,
            Method::POST,
            "directories",
            Some(json!({"name":name,"parent":""})),
        )
        .await["id"]
            .clone()
    }
    async fn source(h: &Harness, s: &Session) -> Value {
        named_source(h, s, "invoice.txt").await
    }
    async fn named_source(h: &Harness, s: &Session, name: &str) -> Value {
        attachment_source(h, s, name, "ZGF0YQ==").await
    }
    async fn attachment_source(
        h: &Harness,
        s: &Session,
        name: &str,
        base64_payload: &str,
    ) -> Value {
        let id = create_local_folder(h, s, &format!("Invoices-{}", Uuid::new_v4())).await;
        let data=b"From: sender@example.test\r\nSubject: Export\r\nMessage-ID: <export@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=mix\r\n\r\n--mix\r\nContent-Type: text/plain\r\n\r\nhello\r\n--mix\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=invoice.txt\r\nContent-Transfer-Encoding: base64\r\n\r\nZGF0YQ==\r\n--mix--\r\n";
        let message = std::str::from_utf8(data)
            .unwrap()
            .replace(
                "<export@example.test>",
                &format!("<{}@example.test>", Uuid::new_v4()),
            )
            .replace("ZGF0YQ==", base64_payload)
            .replace("filename=invoice.txt", &format!("filename=\"{name}\""));
        let response = h
            .send(multipart_request(
                &format!("/api/v1/folders/{id}/import"),
                Some(s),
                &[("test.eml", message.as_bytes())],
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let list = body_json(
            h.send(request_json(
                Method::POST,
                "/api/v1/rpc/emails_list",
                Some(s),
                Some(json!({"query":{"folderId":id}})),
            ))
            .await,
        )
        .await;
        let email = list["data"]["items"][0]["id"].as_str().unwrap();
        let detail = body_json(
            h.send(request_json(
                Method::GET,
                &format!("/api/v1/emails/{email}"),
                Some(s),
                None,
            ))
            .await,
        )
        .await;
        let attachment = detail["data"]["attachments"][0]["id"].as_str().unwrap();
        json!({"requestId":Uuid::new_v4().to_string(),"revision":1,"emailId":email,"attachmentIds":[attachment]})
    }
    async fn wait(h: &Harness, s: &Session, id: &Value) -> Value {
        let path = format!("jobs/{}", id.as_str().unwrap());
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let r = call(h, s, Method::GET, &path, None).await["items"].clone();
                if r.as_array()
                    .unwrap()
                    .iter()
                    .all(|x| matches!(x["status"].as_str(), Some("done" | "failed" | "cancelled")))
                {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn attachment_export_rebuilds_stale_pdf_alongside_read_and_download() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let destination = folder(&h, &s, "Contracts").await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":destination,"independent":false})),
        )
        .await;
        let pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n";
        let mut req = attachment_source(&h, &s, "contract.pdf", &STANDARD.encode(pdf)).await;
        req["folders"] = json!([destination]);
        let email = req["emailId"].as_str().unwrap();
        let part = req["attachmentIds"][0].as_str().unwrap();
        let path = std::fs::read_dir(h.data.path().join("mail"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "sqlite3"))
            .unwrap();
        let db = rusqlite::Connection::open(path).unwrap();
        assert_eq!(
            db.execute(
                "UPDATE message_bodies SET sanitizer_version=10 WHERE message_id=?1",
                [email]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            db.execute(
                "UPDATE message_parts SET size=416000,mime_type='text/plain' WHERE message_id=?1",
                [email]
            )
            .unwrap(),
            1
        );
        let message = format!("/api/v1/emails/{email}");
        let download = format!("{message}/attachments/{part}/download");
        let (reader, attachment, _) = tokio::join!(
            h.send(request_json(Method::GET, &message, Some(&s), None)),
            h.send(request_json(Method::GET, &download, Some(&s), None)),
            call(&h, &s, Method::POST, "jobs", Some(req.clone()))
        );
        let info = body_json(reader).await;
        assert_eq!(info["data"]["attachments"][0]["size"], pdf.len());
        assert_eq!(attachment.status(), StatusCode::OK);
        assert_eq!(body_bytes(attachment).await, pdf);
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[0]["status"], "done", "{result}");
        assert_eq!(
            std::fs::read(root.path().join("Contracts/contract.pdf")).unwrap(),
            pdf
        );
        assert_eq!(
            h.send(request_json(Method::GET, &download, None, None))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert!(
            !h.send(request_json(
                Method::GET,
                &format!("{message}/attachments/wrong/download"),
                Some(&s),
                None
            ))
            .await
            .status()
            .is_success()
        );
    }

    #[test]
    fn attachment_export_with_one_blocking_thread_and_browsed_folders() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let result = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), async {
                let root = test_support::instance_dir();
                std::fs::create_dir_all(root.path().join("A/B")).unwrap();
                let h = Harness::with_exports(Some(root.path()));
                let s = h.register_owner().await;
                let db = rusqlite::Connection::open(h.data.path().join("auth/instance.sqlite3"))
                    .unwrap();
                let count = || {
                    db.query_row(
                        "SELECT count(*) FROM attachment_export_directories",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap()
                };
                let top = call(&h, &s, Method::GET, "directories", None).await;
                let parent = top["items"][0]["id"].as_str().unwrap();
                let nested = call(
                    &h,
                    &s,
                    Method::GET,
                    &format!("directories?id={parent}"),
                    None,
                )
                .await;
                let child = &nested["items"][0]["id"];
                assert_eq!(nested["items"][0]["path"], "A/B");
                assert_eq!(count(), 0);
                call(
                    &h,
                    &s,
                    Method::PATCH,
                    "settings",
                    Some(json!({"revision":0,"enabled":true,"folder":parent,"independent":false})),
                )
                .await;
                assert_eq!(count(), 1);
                let mut req = source(&h, &s).await;
                req["folders"] = json!([child]);
                call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
                let items = wait(&h, &s, &req["requestId"]).await;
                assert_eq!(items[0]["status"], "done");
                assert_eq!(count(), 2);
                assert_eq!(
                    std::fs::read(root.path().join("A/B/invoice.txt")).unwrap(),
                    b"data"
                );
            })
            .await
        });
        runtime.shutdown_timeout(Duration::from_secs(1));
        result.expect("Core metadata and content must not wait on the calling blocking thread");
    }
    #[tokio::test]
    async fn attachment_export_reclaimed_path_retires_the_old_cleanup_right() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let a = folder(&h, &s, "A").await;
        let b = folder(&h, &s, "B").await;
        let mut req = source(&h, &s).await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":a,"independent":false})),
        )
        .await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let original = wait(&h, &s, &req["requestId"]).await;
        let old = &original[0]["location"];
        let dest = json!({"revision":1,"folder":b,"independent":false});
        let plan = call(
            &h,
            &s,
            Method::POST,
            "migrations/preview",
            Some(dest.clone()),
        )
        .await;
        let migration = Uuid::new_v4().to_string();
        call(
            &h,
            &s,
            Method::POST,
            "migrations",
            Some(json!({"requestId":migration,"destination":dest,"token":plan["token"]})),
        )
        .await;
        let migrated = wait(&h, &s, &json!(migration)).await;
        let path = root.path().join("A/invoice.txt");
        let inode = path.metadata().unwrap().ino();
        let candidates = format!("migrations/{migration}/cleanup-candidates");
        assert_eq!(
            call(&h, &s, Method::GET, &candidates, None).await[0]["id"],
            *old
        );
        for (action, expected) in [("hide", 0), ("restore", 1)] {
            call(
                &h,
                &s,
                Method::POST,
                "jobs/batch",
                Some(json!({"action":action,"ids":[migration]})),
            )
            .await;
            assert_eq!(
                call(&h, &s, Method::GET, &candidates, None)
                    .await
                    .as_array()
                    .unwrap()
                    .len(),
                expected
            );
        }
        std::fs::remove_file(&path).unwrap();
        req["folders"] = json!([a]);
        req["revision"] = json!(2);
        req["requestId"] = json!(Uuid::new_v4().to_string());
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let manual = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(path.metadata().unwrap().ino(), inode);
        let fresh = &manual[0]["location"];
        assert_ne!(*fresh, *old);
        assert_eq!(
            call(&h, &s, Method::GET, &candidates, None).await,
            json!([])
        );
        // A stale scope must be rejected before a proof is consumed.
        let payload = json!({"ids":[old],"proof":{"password":"unused"}});
        let stale = h
            .send(request_json(
                Method::POST,
                &format!("/api/v1/attachment-exports/migrations/{migration}/cleanup"),
                Some(&s),
                Some(payload),
            ))
            .await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        let payload = json!({"ids":[migrated[0]["location"]],"last":[],"proof":{"password":"correct horse battery"}});
        let result = call(&h, &s, Method::POST, "files/delete", Some(payload)).await;
        assert!(result[0]["error"].is_null());
        let preview = call(
            &h,
            &s,
            Method::POST,
            "files/preview-delete",
            Some(json!({"ids":[fresh]})),
        )
        .await;
        assert_eq!(preview["last"], json!([fresh]));
        assert_eq!(std::fs::read(path).unwrap(), b"data");
    }

    #[tokio::test]
    async fn attachment_export_interrupted_delete_requires_explicit_recovery() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let a = folder(&h, &s, "A").await;
        let req = source(&h, &s).await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":a,"independent":false})),
        )
        .await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        let id = result[0]["location"].as_i64().unwrap();
        let original = root.path().join("A/invoice.txt");
        let name = format!(".mailx-{}", Uuid::new_v4());
        let held = root.path().join("A").join(&name);
        let interrupt = || {
            let db =
                rusqlite::Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
            db.execute(
                "UPDATE attachment_export_locations SET removing=? WHERE id=?",
                rusqlite::params![name, id],
            )
            .unwrap();
            std::fs::rename(&original, &held).unwrap();
        };
        interrupt();
        let checked = call(&h, &s, Method::POST, "files/verify", Some(json!({"id":id}))).await;
        assert_eq!(checked["recovery"], "staged");
        let mut proof = json!({"proof":{"password":"correct horse battery"}});
        let path = format!("files/{id}/restore");
        std::fs::write(&original, b"keep").unwrap();
        assert_eq!(
            call(&h, &s, Method::POST, &path, Some(proof.clone())).await[0]["error"],
            "conflict"
        );
        assert_eq!(std::fs::read(&original).unwrap(), b"keep");
        std::fs::remove_file(&original).unwrap();
        assert!(call(&h, &s, Method::POST, &path, Some(proof.clone())).await[0]["error"].is_null());
        assert_eq!(std::fs::read(&original).unwrap(), b"data");
        assert!(!held.exists());
        interrupt();
        let preview = call(
            &h,
            &s,
            Method::POST,
            "files/preview-delete",
            Some(json!({"ids":[id]})),
        )
        .await;
        assert_eq!(preview["interrupted"], json!([id]));
        proof["ids"] = json!([id]);
        proof["last"] = json!([id]);
        let mut stale = proof.clone();
        stale["proof"]["password"] = json!("unused");
        let r = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/files/delete",
                Some(&s),
                Some(stale),
            ))
            .await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(held.exists());
        std::fs::write(&original, b"keep").unwrap();
        proof["interrupted"] = json!([id]);
        assert!(
            call(&h, &s, Method::POST, "files/delete", Some(proof)).await[0]["error"].is_null()
        );
        assert_eq!(std::fs::read(original).unwrap(), b"keep");
        assert!(!held.exists());
    }

    #[tokio::test]
    async fn attachment_export_migration() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let old = folder(&h, &s, "old").await;
        let new = folder(&h, &s, "new").await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":old,"independent":true})),
        )
        .await;
        let req = source(&h, &s).await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let file = wait(&h, &s, &req["requestId"]).await;
        let id = &file[0]["location"];
        let destination = json!({"revision":1,"folder":new,"independent":false});
        let preview = call(
            &h,
            &s,
            Method::POST,
            "migrations/preview",
            Some(destination.clone()),
        )
        .await;
        assert_eq!(preview["count"], 1);
        assert_eq!(preview["bytes"], 4);
        let apply = json!({"requestId":Uuid::new_v4().to_string(),"destination":destination,"token":preview["token"]});
        let run = call(&h, &s, Method::POST, "migrations", Some(apply.clone())).await;
        let result = wait(&h, &s, &run["id"]).await;
        assert_eq!(result[0]["source"], *id);
        assert_eq!(result[0]["oldPath"], "old");
        let original = root.path().join("old/invoice.txt");
        let migrated = root.path().join("new/invoice.txt");
        assert_ne!(
            original.metadata().unwrap().ino(),
            migrated.metadata().unwrap().ino()
        );
        assert_eq!(std::fs::read(&original).unwrap(), b"data");
        let cleanup = || json!({"ids":[id],"proof":{"password":"correct horse battery"}});
        let uri = format!("migrations/{}/cleanup", run["id"].as_str().unwrap());
        std::fs::write(&migrated, b"edit").unwrap();
        let result = call(&h, &s, Method::POST, &uri, Some(cleanup())).await;
        assert_eq!(result[0]["error"], "changed");
        assert!(original.exists());
        std::fs::write(&migrated, b"data").unwrap();
        let result = call(&h, &s, Method::POST, &uri, Some(cleanup())).await;
        assert!(result[0]["error"].is_null(), "{result}");
        assert!(!original.exists());
        assert_eq!(std::fs::read(&migrated).unwrap(), b"data");
        let settings = call(&h, &s, Method::GET, "settings", None).await;
        assert_eq!(settings["settings"]["folder"]["id"], new);
    }
    #[tokio::test]
    async fn attachment_export_manual_selection_stays_out_of_migration() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let old = folder(&h, &s, "old").await;
        let new = folder(&h, &s, "new").await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":old,"independent":false})),
        )
        .await;
        let mut req = source(&h, &s).await;
        req["folders"] = json!([old]);
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let file = wait(&h, &s, &req["requestId"]).await;
        let preview = call(
            &h,
            &s,
            Method::POST,
            "migrations/preview",
            Some(json!({"revision":1,"folder":new,"independent":false})),
        )
        .await;
        assert_eq!(preview["count"], 0);
        let other = root.path().join("old/other");
        std::fs::write(&other, b"unrelated").unwrap();
        let original = root.path().join("old/invoice.txt");
        std::fs::remove_file(&original).unwrap();
        std::os::unix::fs::symlink(&other, &original).unwrap();
        let remove = || json!({"ids":[file[0]["location"]],"last":[file[0]["location"]],"proof":{"password":"correct horse battery"}});
        let result = call(&h, &s, Method::POST, "files/delete", Some(remove())).await;
        assert_eq!(result[0]["error"], "changed");
        assert_eq!(std::fs::read(&other).unwrap(), b"unrelated");
        assert!(original.is_symlink());
        std::fs::remove_file(&original).unwrap();
        let result = call(&h, &s, Method::POST, "files/delete", Some(remove())).await;
        assert!(result[0]["error"].is_null());
        assert_eq!(std::fs::read(&other).unwrap(), b"unrelated");
    }
    #[tokio::test]
    async fn attachment_export_stale_delete_preview_requires_new_confirmation() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let a = folder(&h, &s, "A").await;
        let b = folder(&h, &s, "B").await;
        let mut req = source(&h, &s).await;
        req["folders"] = json!([a, b]);
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":a,"independent":false})),
        )
        .await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        let a = &result[0]["location"];
        let b = &result[1]["location"];
        // Both dialogs opened while the other location was still intact.
        for id in [a, b] {
            let preview = call(
                &h,
                &s,
                Method::POST,
                "files/preview-delete",
                Some(json!({"ids":[id]})),
            )
            .await;
            assert_eq!(preview["last"], json!([]));
        }
        let payload = |id: &Value, last: Value| json!({"ids":[id],"last":last,"proof":{"password":"correct horse battery"}});
        let first = call(
            &h,
            &s,
            Method::POST,
            "files/delete",
            Some(payload(a, json!([]))),
        )
        .await;
        assert!(first[0]["error"].is_null());
        let stale = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/files/delete",
                Some(&s),
                Some(payload(b, json!([]))),
            ))
            .await;
        assert_eq!(stale.status(), StatusCode::CONFLICT);
        assert_eq!(body_json(stale).await["error"]["field"], "review");
        let survivor = root.path().join("B/invoice.txt");
        assert_eq!(std::fs::read(&survivor).unwrap(), b"data");
        let confirmed = call(
            &h,
            &s,
            Method::POST,
            "files/delete",
            Some(payload(b, json!([b]))),
        )
        .await;
        assert!(confirmed[0]["error"].is_null());
        assert!(!survivor.exists());
    }

    #[tokio::test]
    async fn attachment_export_independent_policy_and_last_location() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let a = folder(&h, &s, "A").await;
        let b = folder(&h, &s, "B").await;
        let mut req = source(&h, &s).await;
        req["folders"] = json!([a, b]);
        let settings = |revision, independent| json!({"revision":revision,"enabled":true,"folder":a,"independent":independent});
        call(&h, &s, Method::PATCH, "settings", Some(settings(0, false))).await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let first = wait(&h, &s, &req["requestId"]).await;
        let checked = call(
            &h,
            &s,
            Method::POST,
            "files/verify",
            Some(json!({"id":first[0]["location"]})),
        )
        .await;
        assert_eq!(checked["shared"], true);
        let preview = || json!({"ids":[first[0]["location"]]});
        let result = call(
            &h,
            &s,
            Method::POST,
            "files/preview-delete",
            Some(preview()),
        )
        .await;
        assert_eq!(result["last"], json!([]));
        let name = root.path().join("B/invoice.txt");
        std::fs::remove_file(&name).unwrap();
        let result = call(
            &h,
            &s,
            Method::POST,
            "files/preview-delete",
            Some(preview()),
        )
        .await;
        assert_eq!(result["last"], preview()["ids"]);
        std::fs::hard_link(root.path().join("A/invoice.txt"), &name).unwrap();
        call(&h, &s, Method::PATCH, "settings", Some(settings(1, true))).await;
        req["requestId"] = json!(Uuid::new_v4().to_string());
        req["revision"] = json!(2);
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        for row in result.as_array().unwrap() {
            assert_eq!(row["kind"], "copy");
            assert_eq!(row["name"], "invoice (1).txt");
        }
        let a = root.path().join("A/invoice (1).txt");
        let b = root.path().join("B/invoice (1).txt");
        assert_eq!(a.metadata().unwrap().nlink(), 1);
        assert_ne!(a.metadata().unwrap().ino(), b.metadata().unwrap().ino());
        assert_eq!(name.metadata().unwrap().nlink(), 2);
        req["requestId"] = json!(Uuid::new_v4().to_string());
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[0]["kind"], "existing");
        assert_eq!(result[1]["kind"], "existing");
    }
    #[tokio::test]
    async fn attachment_export_shelving_preserves_other_failures_and_requires_selected_positions() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let dir = folder(&h, &s, "A").await;
        let db = rusqlite::Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO attachment_export_jobs VALUES('mixed','x',1,0,NULL)",
            [],
        )
        .unwrap();
        let publish = |name: &str| {
            json!({"name":name,"parent":"test","temp":format!(".mailx-{}",Uuid::new_v4()),
            "stamp":{"identity":"synthetic","size":1,"digest":"test"},"kind":"copy"})
            .to_string()
        };
        let journals = [publish("one.txt"), publish("two.txt")];
        let writing = json!({"writing":format!(".mailx-{}",Uuid::new_v4()),"identity":"synthetic"})
            .to_string();
        db.execute("INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status,error,pending,wake) VALUES
            ('mixed','m','e','1','x',?1,0,0,'done',NULL,NULL,0),
            ('mixed','m','e','2','x',?1,0,0,'failed','unverified',?2,0),
            ('mixed','m','e','3','x',?1,0,0,'failed','full',NULL,0),
            ('mixed','m','e','4','x',?1,0,0,'waiting',NULL,?4,unixepoch()+3600),
            ('mixed','m','e','5','x',?1,0,0,'waiting',NULL,?3,unixepoch()+3600)",
            rusqlite::params![dir.as_str().unwrap(),journals[0],writing,journals[1]]).unwrap();
        let result = call(&h, &s, Method::GET, "jobs/mixed", None).await;
        assert_eq!(result["items"][1]["canShelve"], true);
        assert_eq!(result["items"][3]["canShelve"], true);
        assert_eq!(result["items"][4]["canShelve"], false);
        for invalid in [
            json!({}),
            json!({"itemIds":[]}),
            json!({"itemIds":[2,2]}),
            json!({"itemIds":[2,20]}),
        ] {
            let r = h
                .send(request_json(
                    Method::POST,
                    "/api/v1/attachment-exports/jobs/mixed/shelve",
                    Some(&s),
                    Some(invalid),
                ))
                .await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        }
        let ids = json!({"itemIds":[1,2,3,4,5]});
        let result = call(&h, &s, Method::POST, "jobs/mixed/shelve", Some(ids)).await;
        assert_eq!(result, json!({"id":"mixed","changed":2,"skipped":3}));
        let result = call(&h, &s, Method::GET, "jobs?group=shelved", None).await;
        assert_eq!(result["items"][0]["shelved"], 2);
        assert_eq!(result["items"][0]["failed"], 1);
        assert_eq!(result["attention"], 1);
        db.execute("UPDATE attachment_export_items SET status='done',pending=NULL,error=NULL WHERE id IN (3,5)",[]).unwrap();
        db.execute("UPDATE attachment_export_jobs SET finished=1", [])
            .unwrap();
        assert_eq!(
            call(&h, &s, Method::GET, "jobs/summary", None).await["attention"],
            0
        );
        let hide = call(
            &h,
            &s,
            Method::POST,
            "jobs/batch",
            Some(json!({"ids":["mixed"],"action":"hide"})),
        )
        .await;
        assert_eq!(hide[0]["changed"], 0);
        let restored = call(
            &h,
            &s,
            Method::POST,
            "jobs/mixed/unshelve",
            Some(json!({"itemIds":[2]})),
        )
        .await;
        assert_eq!(restored["changed"], 1);
        let result = call(&h, &s, Method::GET, "jobs/mixed", None).await;
        assert_eq!(result["items"][1]["status"], "failed");
        assert_eq!(result["items"][1]["error"], "unverified");
        assert_eq!(result["items"][3]["status"], "shelved");
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM attachment_export_items WHERE pending IN (?,?)",
                journals,
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            2
        );
        assert_eq!(
            call(&h, &s, Method::GET, "jobs/summary", None).await["attention"],
            1
        );
    }
    #[tokio::test]
    async fn attachment_export_original_name_never_becomes_a_path_and_retry_skips_success() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let dest = folder(&h, &s, "docs").await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":dest,"independent":false})),
        )
        .await;
        let req = named_source(&h, &s, "a:b?.txt").await;
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[0]["originalName"], "a:b?.txt");
        let safe = result[0]["base"].as_str().unwrap();
        assert!(!safe.contains([':', '?']));
        assert_eq!(
            std::fs::read(root.path().join("docs").join(safe)).unwrap(),
            b"data"
        );
        for name in ["a%3Ab%3F.txt", safe] {
            let page = call(&h, &s, Method::GET, &format!("jobs?name={name}"), None).await;
            assert_eq!(page["items"][0]["id"], req["requestId"]);
        }
        let retry = format!("jobs/{}/retry", req["requestId"].as_str().unwrap());
        let skipped = call(
            &h,
            &s,
            Method::POST,
            &retry,
            Some(json!({"itemIds":[result[0]["id"]]})),
        )
        .await;
        assert_eq!(
            skipped,
            json!({"id":req["requestId"],"changed":0,"skipped":1})
        );
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":1,"enabled":false,"folder":dest,"independent":false})),
        )
        .await;
        assert_eq!(
            h.send(request_json(
                Method::POST,
                &format!("/api/v1/attachment-exports/{retry}"),
                Some(&s),
                Some(json!({}))
            ))
            .await
            .status(),
            StatusCode::CONFLICT
        );
    }
    #[tokio::test]
    async fn attachment_export_queue() {
        let root = test_support::instance_dir();
        let h = Harness::with_exports(Some(root.path()));
        let s = h.register_owner().await;
        let default = folder(&h, &s, "default").await;
        let a = folder(&h, &s, "A").await;
        let b = folder(&h, &s, "B").await;
        call(
            &h,
            &s,
            Method::PATCH,
            "settings",
            Some(json!({"revision":0,"enabled":true,"folder":default,"independent":false})),
        )
        .await;
        let mut req = source(&h, &s).await;
        req["folders"] = json!([a, b]);
        for _ in 0..2 {
            call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        }
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[0]["kind"], "copy", "{result}");
        assert_eq!(result[1]["kind"], "link", "{result}");
        let page = call(&h, &s, Method::GET, "jobs", None).await;
        assert_eq!(page["attention"], 0);
        let jobs = &page["items"];
        assert_eq!(jobs.as_array().unwrap().len(), 1);
        assert_eq!(jobs[0]["done"], 2);
        let file = root.path().join("A/invoice.txt");
        assert_eq!(std::fs::read(&file).unwrap(), b"data");
        assert_eq!(file.metadata().unwrap().nlink(), 2);
        assert_eq!(
            std::fs::read_dir(root.path().join("default"))
                .unwrap()
                .count(),
            0
        );
        req["requestId"] = json!(Uuid::new_v4().to_string());
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[1]["kind"], "existing");
        std::fs::write(&file, b"edit").unwrap();
        req["requestId"] = json!(Uuid::new_v4().to_string());
        call(&h, &s, Method::POST, "jobs", Some(req.clone())).await;
        let result = wait(&h, &s, &req["requestId"]).await;
        assert_eq!(result[0]["name"], "invoice (1).txt");
        assert_eq!(std::fs::read(&file).unwrap(), b"edit");
        let files = call(&h, &s, Method::GET, "files?folder=A&name=invoice", None).await;
        let rows = files["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let record = &rows[1];
        assert_eq!(record["checked"], false);
        assert!(record["problem"].is_null() && record["shared"].is_null());
        let checked = call(
            &h,
            &s,
            Method::POST,
            "files/verify",
            Some(json!({"id":record["id"]})),
        )
        .await;
        assert_eq!(checked["checked"], true);
        assert_eq!(checked["problem"], "changed");
        let current = call(
            &h,
            &s,
            Method::POST,
            "files/verify",
            Some(json!({"id":rows[0]["id"]})),
        )
        .await;
        assert_eq!(current["shared"], true);
        assert_eq!(current["id"], rows[0]["id"]);
        let delete = |password: &str| json!({"ids":[rows[0]["id"],rows[1]["id"]],"last":[],"proof":{"password":password}});
        let denied = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/files/delete",
                Some(&s),
                Some(delete("incorrect")),
            ))
            .await;
        assert!(!denied.status().is_success());
        let other = root.path().join("A/invoice (1).txt");
        assert!(other.exists());
        let result = call(
            &h,
            &s,
            Method::POST,
            "files/delete",
            Some(delete("correct horse battery")),
        )
        .await;
        assert_eq!(result[0]["error"], Value::Null);
        assert_eq!(result[1]["error"], "changed");
        assert!(!other.exists());
        assert_eq!(std::fs::read(&file).unwrap(), b"edit");
        assert_eq!(
            std::fs::read(root.path().join("B/invoice (1).txt")).unwrap(),
            b"data"
        );
    }
}
