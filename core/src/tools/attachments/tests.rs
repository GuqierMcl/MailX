use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::tools::{AccountScope, Grant, RequestContext};
use crate::{Caller, CoreEvent, CreateDraftRequest, MailAddress, MailxCore, QueueSendRequest};

struct Fixture {
    directory: TempDir,
    core: MailxCore,
    tools: Tools,
    draft: Draft,
    changes: Arc<Mutex<usize>>,
}

fn fixture() -> Fixture {
    let directory = TempDir::new().unwrap();
    let changes = Arc::new(Mutex::new(0));
    let sink = changes.clone();
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[b"Content-Type: text/plain\r\n\r\nSynthetic"],
        Arc::new(move |event: &CoreEvent| {
            if matches!(event, CoreEvent::DraftChanged(_)) {
                *sink.lock().unwrap() += 1;
            }
        }),
    )
    .unwrap();
    // Queue-state tests never start a send worker or contact a server.
    core.begin_shutdown();
    let account = core.get_email(&emails[0]).unwrap().summary.account_id;
    let draft = core
        .draft_create(
            CreateDraftRequest {
                sender_address: None,
                account_id: Some(account),
                to: vec![MailAddress {
                    name: None,
                    address: "recipient@example.invalid".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: "Synthetic".into(),
                body_html: "<p>Test</p>".into(),
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            "",
        )
        .unwrap();
    *changes.lock().unwrap() = 0;
    let tools = Tools::new(core.clone(), String::new);
    Fixture {
        directory,
        core,
        tools,
        draft,
        changes,
    }
}

fn contexts() -> [RequestContext; 2] {
    [
        Principal::LocalMcp {
            connection_id: "test-connection".into(),
            client_name: None,
        },
        Principal::BuiltinAgent {
            run_id: "test-run".into(),
        },
    ]
    .map(|principal| RequestContext::new(principal, Grant::mcp_default(), "attachment-test"))
}

fn input(f: &Fixture) -> Value {
    json!({
        "action": "add",
        "draftId": f.draft.id,
        "expectedRevision": f.draft.revision,
        "filePath": f.directory.path().join("report.txt"),
    })
}

#[tokio::test]
async fn attachment_round_trip_preserves_provenance_and_source_file() {
    for ctx in contexts() {
        let f = fixture();
        let path = f.directory.path().join("report.txt");
        std::fs::write(&path, b"Report contents").unwrap();
        let result = f.tools.call(&ctx, "draft_attachments", input(&f)).unwrap();
        assert_eq!(result["revision"], f.draft.revision + 1);
        assert_eq!(result["attachment"]["name"], "report.txt");
        assert_eq!(result["attachment"]["size"], 15);
        assert_eq!(result["attachment"]["inline"], false);
        assert_eq!(
            result["attachment"]["origin"],
            match ctx.principal {
                Principal::LocalMcp { .. } => "mcp",
                Principal::BuiltinAgent { .. } => "ai",
            }
        );
        assert!(!result.to_string().contains(path.to_str().unwrap()));
        let read = f
            .tools
            .call(&ctx, "draft_read", json!({"draftId": f.draft.id}))
            .unwrap();
        assert_eq!(read["attachments"][0], result["attachment"]);
        let removed = f
            .tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "remove",
                    "draftId": f.draft.id,
                    "expectedRevision": result["revision"],
                    "attachmentId": result["attachment"]["id"],
                }),
            )
            .unwrap();
        assert_eq!(removed["removed"], true);
        assert_eq!(removed["revision"], f.draft.revision + 2);
        assert!(
            f.core
                .get_draft(&f.draft.id)
                .unwrap()
                .attachments
                .is_empty()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"Report contents");
        assert_eq!(*f.changes.lock().unwrap(), 2);
    }
}

#[tokio::test]
async fn scope_and_grant_are_checked_before_the_file_is_opened() {
    let f = fixture();
    let mut ctx = contexts()[0].clone();
    ctx.grant = Grant::new(
        AccountScope::Only(vec![]),
        [Action::DraftWrite, Action::FilesRead],
    );
    assert_eq!(
        f.tools
            .call(&ctx, "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
    ctx.grant = Grant::new(AccountScope::All, [Action::MailRead]);
    assert_eq!(
        f.tools
            .call(&ctx, "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );
    ctx.grant = Grant::new(AccountScope::All, [Action::DraftWrite]);
    assert_eq!(
        f.tools
            .call(&ctx, "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );
    assert!(
        f.core
            .get_draft(&f.draft.id)
            .unwrap()
            .attachments
            .is_empty()
    );
    assert_eq!(*f.changes.lock().unwrap(), 0);
}

#[tokio::test]
async fn stale_open_and_queued_drafts_fail_before_file_io() {
    let f = fixture();
    let ctx = contexts()[0].clone();
    let mut stale = input(&f);
    stale["expectedRevision"] = json!(f.draft.revision + 1);
    assert_eq!(
        f.tools
            .call(&ctx, "draft_attachments", stale)
            .unwrap_err()
            .code,
        ToolErrorCode::Conflict
    );
    let open = Tools::new(f.core.clone(), String::new).with_draft_open_check(|_| true);
    assert_eq!(
        open.call(&ctx, "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::DraftOpen
    );
    f.core
        .queue_send(
            Caller::Composer,
            QueueSendRequest {
                draft_id: f.draft.id.clone(),
                expected_revision: f.draft.revision,
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
                smime: None,
            },
            30,
        )
        .unwrap();
    assert_eq!(
        f.tools
            .call(&ctx, "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::DraftLocked
    );
    assert!(
        f.core
            .get_draft(&f.draft.id)
            .unwrap()
            .attachments
            .is_empty()
    );
}

#[tokio::test]
async fn an_editor_opened_during_file_io_prevents_the_change() {
    let f = fixture();
    std::fs::write(f.directory.path().join("report.txt"), b"Test").unwrap();
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = checks.clone();
    let tools = Tools::new(f.core.clone(), String::new)
        .with_draft_open_check(move |_| seen.fetch_add(1, Ordering::SeqCst) > 0);
    assert_eq!(
        tools
            .call(&contexts()[0], "draft_attachments", input(&f))
            .unwrap_err()
            .code,
        ToolErrorCode::DraftOpen
    );
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert!(
        f.core
            .get_draft(&f.draft.id)
            .unwrap()
            .attachments
            .is_empty()
    );
    assert_eq!(*f.changes.lock().unwrap(), 0);
}

#[tokio::test]
async fn names_are_cleaned_and_callers_cannot_forge_origin() {
    let f = fixture();
    std::fs::write(f.directory.path().join("report.txt"), b"Test").unwrap();
    let ctx = &contexts()[0];
    let mut forged = input(&f);
    forged["origin"] = json!("user");
    assert_eq!(
        f.tools
            .call(ctx, "draft_attachments", forged)
            .unwrap_err()
            .code,
        ToolErrorCode::InvalidInput
    );
    let mut renamed = input(&f);
    renamed["fileName"] = json!("../../final.txt");
    let added = f.tools.call(ctx, "draft_attachments", renamed).unwrap();
    assert_eq!(added["attachment"]["name"], "final.txt");
    assert_eq!(added["attachment"]["origin"], "mcp");
    let mut removal = json!({"action": "remove", "draftId": f.draft.id,
        "expectedRevision": f.draft.revision, "attachmentId": added["attachment"]["id"]});
    assert_eq!(
        f.tools
            .call(ctx, "draft_attachments", removal.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::Conflict
    );
    removal["expectedRevision"] = added["revision"].clone();
    removal["attachmentId"] = json!(uuid::Uuid::new_v4().to_string());
    assert_eq!(
        f.tools
            .call(ctx, "draft_attachments", removal)
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
    assert_eq!(f.core.get_draft(&f.draft.id).unwrap().attachments.len(), 1);
}

#[tokio::test]
async fn an_inline_image_is_added_with_a_content_id_and_can_be_removed_again() {
    let f = fixture();
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        1,
        1,
        image::Rgba([0, 0, 0, 255]),
    ));
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let path = f.directory.path().join("logo.png");
    std::fs::write(&path, png.into_inner()).unwrap();
    let ctx = &contexts()[0];
    let added = f
        .tools
        .call(
            ctx,
            "draft_attachments",
            json!({
                "action": "add", "draftId": f.draft.id, "expectedRevision": f.draft.revision,
                "filePath": path, "inline": true,
            }),
        )
        .unwrap();
    assert_eq!(added["attachment"]["inline"], true);
    let content_id = added["attachment"]["contentId"].as_str().unwrap();
    assert!(crate::drafts::body::cid_of(&format!("cid:{content_id}")).is_some());
    // A file that is not an image is refused rather than stored as an inline row.
    let text = f.directory.path().join("notes.txt");
    std::fs::write(&text, b"not a picture").unwrap();
    assert_eq!(
        f.tools
            .call(
                ctx,
                "draft_attachments",
                json!({
                    "action": "add", "draftId": f.draft.id, "expectedRevision": added["revision"],
                    "filePath": text, "inline": true,
                })
            )
            .unwrap_err()
            .code,
        ToolErrorCode::UnsupportedImage
    );
    // Removing it works like any other attachment.
    let removed = f
        .tools
        .call(
            ctx,
            "draft_attachments",
            json!({
                "action": "remove", "draftId": f.draft.id, "expectedRevision": added["revision"],
                "attachmentId": added["attachment"]["id"],
            }),
        )
        .unwrap();
    assert_eq!(removed["removed"], true);
    assert!(
        f.core
            .get_draft(&f.draft.id)
            .unwrap()
            .attachments
            .is_empty()
    );
}

#[test]
fn local_file_reads_are_bounded_and_errors_do_not_expose_paths() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("secret-name.txt");
    assert_eq!(
        read_file(dir.path(), 10).unwrap_err().code,
        ToolErrorCode::InvalidInput
    );
    let missing = read_file(&path, 10).unwrap_err();
    assert_eq!(missing.code, ToolErrorCode::FileUnavailable);
    assert!(!missing.message.contains("secret-name"));
    assert!(validate_path("relative.txt").is_err());
    std::fs::write(&path, b"123456").unwrap();
    assert_eq!(
        read_file(&path, 5).unwrap_err().code,
        ToolErrorCode::AttachmentTooLarge
    );
    assert_eq!(read_file(&path, 6).unwrap(), b"123456");
}

#[cfg(unix)]
#[test]
fn unix_rejects_symlinks_devices_and_fifos_without_blocking() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let target = dir.path().join("target.txt");
    let link = dir.path().join("link.txt");
    std::fs::write(&target, b"test").unwrap();
    symlink(&target, &link).unwrap();
    assert_eq!(
        read_file(&link, 100).unwrap_err().code,
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        read_file(Path::new("/dev/null"), 100).unwrap_err().code,
        ToolErrorCode::InvalidInput
    );
    let fifo = dir.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        read_file(&fifo, 100).unwrap_err().code,
        ToolErrorCode::InvalidInput
    );
    // Simulate the object seen by open after a metadata/open race. This returns
    // immediately without a writer, then the caller's handle check rejects it.
    assert!(!open_file(&fifo).unwrap().metadata().unwrap().is_file());
}

#[cfg(windows)]
#[test]
fn windows_accepts_disk_paths_but_not_networks_devices_or_streams() {
    for path in [r"C:\Users\test\report.txt", r"\\?\C:\Users\test\report.txt"] {
        assert!(validate_path(path).is_ok());
    }
    for path in [
        r"\\server\share\report.txt",
        r"\\?\UNC\server\share\report.txt",
        r"\\.\pipe\service",
        r"C:\NUL",
        r"C:\con.txt",
        r"C:\COM1",
        r"C:\report.txt:secret",
    ] {
        assert!(validate_path(path).is_err(), "{path}");
    }
}

#[tokio::test]
async fn received_attachment_exports_are_scoped_new_files_and_require_the_write_grant() {
    let directory = TempDir::new().unwrap();
    let raw = b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=parts\r\n\r\n--parts\r\nContent-Type: text/plain\r\n\r\nMessage\r\n--parts\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"../../report.txt\"\r\n\r\nReport contents\r\n--parts--\r\n";
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw],
        Arc::new(|_: &CoreEvent| {}),
    )
    .unwrap();
    let destination = directory.path().join("exports");
    let tools =
        Tools::new(core.clone(), String::new).with_attachment_export_dir(destination.clone());
    let ctx = &contexts()[0];
    let detail = tools
        .call(ctx, "mail_read", json!({"emailId":emails[0]}))
        .unwrap();
    let attachment = &detail["attachments"][0]["id"];
    assert!(attachment.as_str().is_some());
    let input = json!({"emailId":emails[0],"attachmentId":attachment});
    let denied = RequestContext::new(
        ctx.principal.clone(),
        Grant::new(AccountScope::All, [Action::MailRead]),
        "denied-export",
    );
    assert_eq!(
        tools
            .call(&denied, "mail_save_attachment", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );
    assert!(!destination.exists());
    let denied = RequestContext::new(
        ctx.principal.clone(),
        Grant::new(
            AccountScope::Only(vec![]),
            [Action::MailRead, Action::FilesWrite],
        ),
        "hidden-export",
    );
    assert_eq!(
        tools
            .call(&denied, "mail_save_attachment", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
    let unavailable = Tools::new(core, String::new);
    assert_eq!(
        unavailable
            .call(ctx, "mail_save_attachment", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::Unavailable
    );
    let first = tools
        .call(ctx, "mail_save_attachment", input.clone())
        .unwrap();
    let path = Path::new(first["filePath"].as_str().unwrap());
    assert_eq!(path.parent(), Some(destination.as_path()));
    assert_eq!(first["name"], "report.txt");
    assert_eq!(std::fs::read(path).unwrap(), b"Report contents");
    let second = tools
        .call(ctx, "mail_save_attachment", input.clone())
        .unwrap();
    assert_ne!(first["filePath"], second["filePath"]);
    assert_eq!(std::fs::read(path).unwrap(), b"Report contents");
    assert_eq!(
        tools
            .call(&contexts()[1], "mail_save_attachment", input)
            .unwrap_err()
            .code,
        ToolErrorCode::UnknownTool
    );
}

#[test]
fn export_never_overwrites_an_existing_file_or_follows_a_directory_link() {
    let directory = TempDir::new().unwrap();
    export_file(directory.path(), "report.txt", b"original").unwrap();
    assert!(export_file(directory.path(), "report.txt", b"replacement").is_err());
    assert_eq!(
        std::fs::read(directory.path().join("report.txt")).unwrap(),
        b"original"
    );
    #[cfg(unix)]
    {
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(directory.path(), &link).unwrap();
        assert!(export_file(&link, "escaped.txt", b"escape").is_err());
        assert!(!directory.path().join("escaped.txt").exists());
    }
}

#[tokio::test]
async fn draft_attachments_accepts_content_base64_without_files_read_for_remote_mcp_and_ai() {
    use base64::Engine as _;

    for principal in [
        Principal::LocalMcp {
            connection_id: "remote-mcp:tok".into(),
            client_name: Some("Cloud Client".into()),
        },
        Principal::BuiltinAgent {
            run_id: "agent-run".into(),
        },
    ] {
        let f = fixture();
        let grant = match principal {
            Principal::LocalMcp { .. } => Grant::remote_mcp_default(),
            Principal::BuiltinAgent { .. } => {
                let mut g = Grant::mcp_default();
                g.actions.remove(&Action::FilesRead);
                g.actions.remove(&Action::FilesWrite);
                g
            }
        };
        let ctx = RequestContext::new(principal, grant, "b64-test");
        assert!(!ctx.grant.allows(Action::FilesRead));

        let payload = b"Base64 attachment payload";
        let added = f
            .tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": f.draft.revision,
                    "fileName": "../../notes.txt",
                    "contentBase64": base64::engine::general_purpose::STANDARD.encode(payload),
                }),
            )
            .unwrap();
        assert_eq!(added["revision"], f.draft.revision + 1);
        assert_eq!(added["attachment"]["name"], "notes.txt");
        assert_eq!(added["attachment"]["size"], payload.len() as u64);
        assert_eq!(added["attachment"]["inline"], false);
        assert_eq!(
            added["attachment"]["origin"],
            match ctx.principal {
                Principal::LocalMcp { .. } => "mcp",
                Principal::BuiltinAgent { .. } => "ai",
            }
        );

        // Local filePath still requires Action::FilesRead.
        let path_denied = f
            .tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": added["revision"],
                    "filePath": f.directory.path().join("report.txt"),
                }),
            )
            .unwrap_err();
        assert_eq!(path_denied.code, ToolErrorCode::NotPermitted);

        // Inline image over contentBase64 works and returns contentId.
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([0, 0, 0, 255]),
        ));
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let inline_added = f
            .tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": added["revision"],
                    "fileName": "pixel.png",
                    "contentBase64": base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
                    "inline": true,
                }),
            )
            .unwrap();
        assert_eq!(inline_added["attachment"]["inline"], true);
        assert!(inline_added["attachment"]["contentId"].as_str().is_some());

        // Remove succeeds without FilesRead/FilesWrite.
        let removed = f
            .tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "remove",
                    "draftId": f.draft.id,
                    "expectedRevision": inline_added["revision"],
                    "attachmentId": added["attachment"]["id"],
                }),
            )
            .unwrap();
        assert_eq!(removed["removed"], true);
    }
}

#[tokio::test]
async fn draft_attachments_content_base64_enforces_validation_draft_state_and_policy() {
    use base64::Engine as _;

    let f = fixture();
    let ctx = RequestContext::new(
        Principal::LocalMcp {
            connection_id: "remote-mcp:tok".into(),
            client_name: None,
        },
        Grant::remote_mcp_default(),
        "b64-validation",
    );
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"ok");

    // Mutual exclusion with filePath, missing pair, missing fileName, invalid/empty base64.
    for bad in [
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "filePath": f.directory.path().join("a.txt"),
            "fileName": "a.txt",
            "contentBase64": b64,
        }),
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "fileName": "a.txt",
        }),
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "contentBase64": b64,
        }),
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "fileName": "   ",
            "contentBase64": b64,
        }),
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "fileName": "empty.txt",
            "contentBase64": "  \n ",
        }),
        json!({
            "action": "add",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "fileName": "bad.txt",
            "contentBase64": "%%%not-base64%%%",
        }),
        json!({
            "action": "remove",
            "draftId": f.draft.id,
            "expectedRevision": f.draft.revision,
            "attachmentId": "att-1",
            "contentBase64": b64,
        }),
    ] {
        assert_eq!(
            f.tools
                .call(&ctx, "draft_attachments", bad.clone())
                .unwrap_err()
                .code,
            ToolErrorCode::InvalidInput,
            "expected invalidInput for {bad}"
        );
    }

    // Account scope isolation returns NotFound.
    let out_of_scope = RequestContext::new(
        ctx.principal.clone(),
        Grant::new(AccountScope::Only(vec![]), [Action::DraftWrite]),
        "out-of-scope",
    );
    assert_eq!(
        f.tools
            .call(
                &out_of_scope,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": f.draft.revision,
                    "fileName": "ok.txt",
                    "contentBase64": b64,
                })
            )
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );

    // Non-image rejected for inline: true.
    assert_eq!(
        f.tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": f.draft.revision,
                    "fileName": "text.txt",
                    "contentBase64": b64,
                    "inline": true,
                })
            )
            .unwrap_err()
            .code,
        ToolErrorCode::UnsupportedImage
    );

    // Oversized base64 payload exceeding account policy (20 MiB) returns AttachmentTooLarge.
    let too_big = "AAAA".repeat(7 * 1024 * 1024);
    assert_eq!(
        f.tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": f.draft.revision,
                    "fileName": "huge.bin",
                    "contentBase64": too_big,
                })
            )
            .unwrap_err()
            .code,
        ToolErrorCode::AttachmentTooLarge
    );

    // Stale revision and open draft protections still apply.
    assert_eq!(
        f.tools
            .call(
                &ctx,
                "draft_attachments",
                json!({
                    "action": "add",
                    "draftId": f.draft.id,
                    "expectedRevision": f.draft.revision + 1,
                    "fileName": "ok.txt",
                    "contentBase64": b64,
                })
            )
            .unwrap_err()
            .code,
        ToolErrorCode::Conflict
    );
    let open = Tools::new(f.core.clone(), String::new).with_draft_open_check(|_| true);
    assert_eq!(
        open.call(
            &ctx,
            "draft_attachments",
            json!({
                "action": "add",
                "draftId": f.draft.id,
                "expectedRevision": f.draft.revision,
                "fileName": "ok.txt",
                "contentBase64": b64,
            })
        )
        .unwrap_err()
        .code,
        ToolErrorCode::DraftOpen
    );
}

#[tokio::test]
async fn mail_read_attachment_reads_text_and_binary_for_mcp_and_agent_with_bounds() {
    use base64::Engine as _;

    let directory = TempDir::new().unwrap();
    let large_text = "x".repeat(512 * 1024 + 64);
    // Avoid FF FE UTF-16LE BOM so the MIME decoder keeps raw invalid UTF-8 bytes intact.
    let bad_utf8_b64 = base64::engine::general_purpose::STANDARD.encode([0x80u8, 0x81, 0xC3, 0x28]);
    let binary_b64 =
        base64::engine::general_purpose::STANDARD.encode([0x89u8, 0x50, 0x4E, 0x47, 0x00, 0x01]);
    let over_4mb_b64 =
        base64::engine::general_purpose::STANDARD.encode(vec![0xABu8; 4 * 1024 * 1024 + 64]);
    let raw_mixed = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=p1\r\n\r\n\
         --p1\r\nContent-Type: text/plain\r\n\r\nHello\r\n\
         --p1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"../../note.txt\"\r\n\r\nSmall UTF-8 text\r\n\
         --p1\r\nContent-Type: application/json\r\nContent-Disposition: attachment; filename=\"invalid-utf8.json\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{bad_utf8_b64}\r\n\
         --p1\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"blob.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{binary_b64}\r\n\
         --p1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"large.txt\"\r\n\r\n{large_text}\r\n\
         --p1\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"over4m.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{over_4mb_b64}\r\n\
         --p1--\r\n"
    );
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw_mixed.as_bytes()],
        Arc::new(|_: &CoreEvent| {}),
    )
    .unwrap();
    let tools = Tools::new(core.clone(), String::new).without_local_filesystem();
    // Removing local filesystem tools must keep mail_read_attachment available.
    assert!(
        tools
            .list(Audience::Mcp)
            .iter()
            .any(|t| t.id == "mail_read_attachment")
    );
    assert!(
        !tools
            .list(Audience::Mcp)
            .iter()
            .any(|t| t.id == "mail_save_attachment")
    );
    assert!(
        tools
            .list(Audience::BuiltinAgent)
            .iter()
            .any(|t| t.id == "mail_read_attachment")
    );

    let detail = tools
        .call(&contexts()[0], "mail_read", json!({ "emailId": emails[0] }))
        .unwrap();
    let atts = detail["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 5);
    let small_id = atts[0]["id"].as_str().unwrap();
    let bad_utf8_id = atts[1]["id"].as_str().unwrap();
    let binary_id = atts[2]["id"].as_str().unwrap();
    let large_txt_id = atts[3]["id"].as_str().unwrap();
    let over_4mb_id = atts[4]["id"].as_str().unwrap();

    // Both BuiltinAgent and Remote/Local MCP can read the small UTF-8 attachment inline.
    for principal in [
        Principal::LocalMcp {
            connection_id: "remote".into(),
            client_name: None,
        },
        Principal::BuiltinAgent {
            run_id: "ai".into(),
        },
    ] {
        let ctx = RequestContext::new(principal, Grant::remote_mcp_default(), "read-att");
        let res = tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id }),
            )
            .unwrap();
        assert_eq!(res["fileName"], "note.txt");
        assert_eq!(res["encoding"], "utf8");
        assert_eq!(res["content"], "Small UTF-8 text");

        // Forced format: base64 works on the same text attachment.
        let b64 = tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id, "format": "base64" }),
            )
            .unwrap();
        assert_eq!(b64["encoding"], "base64");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(b64["content"].as_str().unwrap())
                .unwrap(),
            b"Small UTF-8 text"
        );
    }

    let ctx = RequestContext::new(
        Principal::LocalMcp {
            connection_id: "remote".into(),
            client_name: None,
        },
        Grant::remote_mcp_default(),
        "read-bounds",
    );

    // Non-UTF8 text MIME and application/octet-stream binary both return base64 cleanly.
    let non_utf8 = tools
        .call(
            &ctx,
            "mail_read_attachment",
            json!({ "emailId": emails[0], "attachmentId": bad_utf8_id }),
        )
        .unwrap();
    assert_eq!(non_utf8["encoding"], "base64");
    let binary = tools
        .call(
            &ctx,
            "mail_read_attachment",
            json!({ "emailId": emails[0], "attachmentId": binary_id }),
        )
        .unwrap();
    assert_eq!(binary["encoding"], "base64");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(binary["content"].as_str().unwrap())
            .unwrap(),
        [0x89u8, 0x50, 0x4E, 0x47, 0x00, 0x01]
    );

    // >512 KiB text falls back to base64 even with format=auto.
    let large_txt = tools
        .call(
            &ctx,
            "mail_read_attachment",
            json!({ "emailId": emails[0], "attachmentId": large_txt_id }),
        )
        .unwrap();
    assert_eq!(large_txt["encoding"], "base64");

    // Default 4 MiB limit blocks >4 MiB unless caller overrides up to 8 MiB.
    assert_eq!(
        tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": over_4mb_id }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::AttachmentTooLarge
    );
    let fetched_over_4mb = tools
        .call(
            &ctx,
            "mail_read_attachment",
            json!({
                "emailId": emails[0],
                "attachmentId": over_4mb_id,
                "maxBytes": 5 * 1024 * 1024
            }),
        )
        .unwrap();
    assert_eq!(fetched_over_4mb["encoding"], "base64");
    assert_eq!(fetched_over_4mb["size"], (4 * 1024 * 1024 + 64) as u64);

    // Invalid maxBytes (>8 MiB), custom maxBytes exceeded, Missing attachment, Permission, AccountScope.
    assert_eq!(
        tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id, "maxBytes": 8 * 1024 * 1024 + 1 }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id, "maxBytes": 2 }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::AttachmentTooLarge
    );
    assert_eq!(
        tools
            .call(
                &ctx,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": format!("{}:99", emails[0]) }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
    let no_mail_read = RequestContext::new(
        ctx.principal.clone(),
        Grant::new(AccountScope::All, [Action::AccountsRead]),
        "no-perm",
    );
    assert_eq!(
        tools
            .call(
                &no_mail_read,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );
    let out_of_scope = RequestContext::new(
        ctx.principal.clone(),
        Grant::new(AccountScope::Only(vec![]), [Action::MailRead]),
        "out-of-scope",
    );
    assert_eq!(
        tools
            .call(
                &out_of_scope,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": small_id }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
}

#[tokio::test]
async fn mail_read_attachment_caps_the_agent_and_follows_the_html_setting() {
    let directory = TempDir::new().unwrap();
    let large_text = "y".repeat(30 * 1024);
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=p1\r\n\r\n\
         --p1\r\nContent-Type: text/plain\r\n\r\nHello\r\n\
         --p1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"big.txt\"\r\n\r\n{large_text}\r\n\
         --p1\r\nContent-Type: text/html; charset=utf-8\r\nContent-Disposition: attachment; filename=\"invoice.html\"\r\n\r\n<p>invoice</p>\r\n\
         --p1--\r\n"
    );
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw.as_bytes()],
        Arc::new(|_: &CoreEvent| {}),
    )
    .unwrap();
    // Default host wiring: the user has not allowed the assistant to read HTML.
    let tools = Tools::new(core.clone(), String::new).without_local_filesystem();
    let detail = tools
        .call(&contexts()[0], "mail_read", json!({ "emailId": emails[0] }))
        .unwrap();
    let atts = detail["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 2);
    let big_id = atts[0]["id"].as_str().unwrap();
    let html_id = atts[1]["id"].as_str().unwrap();

    let agent = RequestContext::new(
        Principal::BuiltinAgent {
            run_id: "ai".into(),
        },
        Grant::mcp_default(),
        "agent-read",
    );
    let mcp = RequestContext::new(
        Principal::LocalMcp {
            connection_id: "test-connection".into(),
            client_name: None,
        },
        Grant::mcp_default(),
        "mcp-read",
    );

    // The assistant loop truncates every result at a fixed character budget, so
    // a larger payload is refused instead of reaching the model half-cut.
    assert_eq!(
        tools
            .call(
                &agent,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": big_id }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::AttachmentTooLarge
    );
    let read_by_mcp = tools
        .call(
            &mcp,
            "mail_read_attachment",
            json!({ "emailId": emails[0], "attachmentId": big_id }),
        )
        .unwrap();
    assert_eq!(read_by_mcp["size"], (30 * 1024) as u64);
    assert_eq!(read_by_mcp["encoding"], "utf8");

    // text/html follows the same switch as mail_read's html field.
    assert_eq!(
        tools
            .call(
                &agent,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": html_id }),
            )
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        tools
            .call(
                &mcp,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": html_id }),
            )
            .unwrap()["content"],
        "<p>invoice</p>"
    );
    let allowed = Tools::new(core, String::new)
        .without_local_filesystem()
        .with_read_mail_html(|| true);
    assert_eq!(
        allowed
            .call(
                &agent,
                "mail_read_attachment",
                json!({ "emailId": emails[0], "attachmentId": html_id }),
            )
            .unwrap()["content"],
        "<p>invoice</p>"
    );
}
