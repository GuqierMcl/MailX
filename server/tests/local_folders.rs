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
