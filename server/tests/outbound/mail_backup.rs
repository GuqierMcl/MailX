//! Full mailbox lifecycle with a real loopback maildrop and two browsers.
use super::{POLICY, create_pop3_account, fake_pop3, pop3_rounds, wait_for_pop3_round};
use crate::support::*;
use axum::response::Response;
use http::StatusCode;
use http_body_util::BodyExt;
use mailx_core::MailxCore;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

const DOWNLOAD: &str = "/api/v1/mail-backups/download";

async fn rpc(h: &Harness, s: &Session, cmd: &str, body: Value) -> Value {
    let r = h.send(s.post(&format!("/api/v1/rpc/{cmd}"), body)).await;
    let status = r.status();
    let result = body_json(r).await;
    assert_eq!(status, StatusCode::OK, "{cmd}: {result}");
    assert_eq!(result["ok"], true, "{cmd}: {result}");
    result["data"].clone()
}
async fn bytes(response: Response) -> Vec<u8> {
    assert_eq!(response.status(), StatusCode::OK);
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}
fn sample() -> String {
    let mime = String::from_utf8(MailxCore::body_test_picture(&MailxCore::body_test_png(
        2, 2,
    )))
    .unwrap();
    let (_, related) = mime.split_once("Content-Type:").unwrap();
    format!("From: sender@example.test\r\nSubject: Launch\r\nMessage-ID: <test@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=mix\r\n\r\n--mix\r\nContent-Type:{related}--mix\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=invoice.txt\r\nContent-Transfer-Encoding: base64\r\n\r\nZGF0YQ==\r\n--mix--\r\n").replace("below",r#"below <a href="https://example.test/docs">Docs</a>"#)
}
async fn backup(h: &Harness, s: &Session, account: &str, expected: u64) -> Value {
    let scope = rpc(h, s, "mail_backup_scope", json!({"accountId":account})).await;
    assert_eq!(scope["canFetchOriginal"], false);
    let selection = json!({"accountId":account,"mailboxSourceId":scope["mailboxSourceId"],"binding":scope["binding"],"folderIds":[scope["folders"][0]["id"]]});
    let preview = rpc(h, s, "mail_backup_preview", selection.clone()).await;
    assert_eq!(preview["protected"], expected, "{preview}");
    assert_eq!(preview["networkRequests"], 0);
    let req = json!({"requestId":Uuid::new_v4(),"selection":selection});
    let run = rpc(h, s, "mail_backup_start", req.clone()).await;
    assert_eq!(rpc(h, s, "mail_backup_start", req).await["id"], run["id"]);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let status = rpc(h, s, "mail_backup_run", json!({"runId":run["id"]})).await;
            if !matches!(status["state"].as_str(), Some("running" | "registering")) {
                assert_eq!(status["state"], "complete", "{status}");
                assert_eq!(status["saved"], 2);
                assert_eq!(status["added"], 2 - expected);
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    scope["folders"][0]["id"].clone()
}
async fn history(h: &Harness, s: &Session, folder: &Value, detached: bool) -> (Value, Value) {
    let sources = rpc(h, s, "mail_backup_sources", json!({})).await;
    assert_eq!(sources.as_array().unwrap().len(), 1);
    let source = &sources[0];
    assert_eq!(source["copies"], 2);
    assert_eq!(source["accountId"].is_null(), detached);
    let runs = rpc(h,s,"mail_backup_runs",json!({"binding":{
        "collectionId":source["collectionId"],"sourceId":source["sourceId"],"version":source["sourceVersion"]
    }})).await;
    assert_eq!(runs[0]["id"], source["latestRun"]);
    assert!(runs[0]["createdAt"].is_string());
    let mut query = json!({"collectionId":source["collectionId"],"sourceId":source["sourceId"],"sourceVersion":source["sourceVersion"],"folderId":folder});
    let mut key = Value::Null;
    for term in ["invoice", "picture", "Launch", "sender@", "下"] {
        query["text"] = json!(term);
        let page = rpc(h, s, "mail_backup_library", query.clone()).await;
        if term == "下" {
            assert_eq!(page["items"], json!([]));
            continue;
        }
        assert_eq!(page["items"].as_array().unwrap().len(), 1, "{term}: {page}");
        key = page["items"][0]["copy"].clone();
    }
    query.as_object_mut().unwrap().remove("text");
    (key, query)
}
async fn open(h: &Harness, s: &Session, other: &Session, copy: &Value) -> (String, Value) {
    let grant = rpc(h, s, "mail_backup_read", json!({"copy":copy})).await;
    let token = &grant["documentToken"];
    let path = format!(
        "/body/{}/{}",
        copy["copyId"].as_str().unwrap(),
        token.as_str().unwrap()
    );
    let html = String::from_utf8(bytes(h.send(get(&path, None)).await).await).unwrap();
    assert!(html.contains("Picture below"), "{html}");
    let cid = format!("{path}/part/picture%40example%2Einvalid");
    assert_eq!(
        bytes(h.send(get(&cid, None)).await).await,
        MailxCore::body_test_png(2, 2)
    );
    let args = json!({"emailId":copy["copyId"],"documentToken":token});
    assert_eq!(
        body_json(
            h.send(other.post("/api/v1/rpc/emails_body_links", args.clone()))
                .await
        )
        .await["error"]["code"],
        "notFound"
    );
    assert!(
        rpc(h, s, "emails_body_links", args)
            .await
            .to_string()
            .contains("example.test/docs")
    );
    let file = &grant["detail"]["attachments"][0];
    assert_eq!(file["fileName"], "invoice.txt", "{grant}");
    (path, file["index"].clone())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod attachment_export {
    use super::*;
    use std::path::Path;

    const JOBS: &str = "/api/v1/attachment-exports/jobs";

    pub(super) async fn transfer(
        h: &Harness,
        s: &Session,
        root: &Path,
        copy: &Value,
        index: &Value,
        expired: &Value,
    ) -> String {
        let dir = h
            .auth_data(s.post(
                "/api/v1/attachment-exports/directories",
                json!({"name":"archive","parent":""}),
            ))
            .await;
        let req = |key: &Value| json!({"requestId":Uuid::new_v4(),"revision":1,"emailId":key["copyId"],"attachmentIds":[format!("backup:{index}")],"backup":key});
        assert_ne!(
            h.send(s.post(JOBS, req(copy))).await.status(),
            StatusCode::OK
        );
        h.auth_data(write(
            "PATCH",
            "/api/v1/attachment-exports/settings",
            s,
            Some(&s.csrf),
            json!({"revision":0,"enabled":true,"folder":dir["id"],"independent":false}),
        ))
        .await;
        assert_ne!(
            h.send(s.post(JOBS, req(expired))).await.status(),
            StatusCode::OK
        );
        let input = req(copy);
        let job = h.auth_data(s.post(JOBS, input.clone())).await;
        assert_eq!(job, h.auth_data(s.post(JOBS, input.clone())).await);
        let mut changed = input;
        changed["backup"] = expired.clone();
        assert_eq!(
            h.send(s.post(JOBS, changed)).await.status(),
            StatusCode::CONFLICT
        );
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let result = h
                    .auth_data(get(
                        &format!("{JOBS}/{}", job["id"].as_str().unwrap()),
                        Some(s),
                    ))
                    .await;
                match result["items"][0]["status"].as_str() {
                    Some("done") => break,
                    Some("failed") => panic!("{result}"),
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(root.join("archive/invoice.txt")).unwrap(),
            b"data"
        );
        job["id"].as_str().unwrap().to_owned()
    }

    // Simulate a process exit immediately after publication. An expired source
    // prevents a fresh read but must never replace the published file.
    fn interrupt_publication(path: &Path, job: &str, expired: &Value) -> String {
        let mut db = rusqlite::Connection::open(path.join("auth/instance.sqlite3")).unwrap();
        let tx = db.transaction().unwrap();
        let (journal, location): (String, i64) = tx
            .query_row(
                "SELECT json_object('temp',?1,'parent',l.parent,'name',l.name,'kind',l.kind,
            'stamp',json_object('size',f.size,'digest',f.digest,'identity',l.identity)),l.id
            FROM attachment_export_locations l JOIN attachment_export_files f ON l.file=f.id
            JOIN attachment_export_items i ON i.location=l.id WHERE i.job=?2",
                rusqlite::params![format!(".mailx-{}", Uuid::new_v4()), job],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        tx.execute("UPDATE attachment_export_items SET status='running',location=NULL,kind=NULL,name=NULL,pending=?1 WHERE job=?2",[&journal,job]).unwrap();
        tx.execute(
            "DELETE FROM attachment_export_locations WHERE id=?1",
            [location],
        )
        .unwrap();
        tx.execute(
            "UPDATE attachment_export_jobs SET finished=NULL WHERE id=?1",
            [job],
        )
        .unwrap();
        tx.execute(
            "UPDATE attachment_export_backups SET copy_ref=?1 WHERE job=?2",
            [&expired.to_string(), job],
        )
        .unwrap();
        tx.commit().unwrap();
        serde_json::from_str::<Value>(&journal).unwrap()["temp"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub(super) async fn verify_recovery(
        h: Harness,
        session: &Session,
        root: &Path,
        job: &str,
        expired: &Value,
    ) {
        let (data, config) = h.stop().await;
        interrupt_publication(data.path(), job, expired);
        let h = Harness::open(data, config);
        wait_for_ready(&h.app).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let result = h
                    .auth_data(get(&format!("{JOBS}/{job}"), Some(session)))
                    .await;
                match result["items"][0]["status"].as_str() {
                    Some("done") => break,
                    Some("failed") => panic!("{result}"),
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read_dir(root.join("archive")).unwrap().count(), 1);
        assert_eq!(
            std::fs::read(root.join("archive/invoice.txt")).unwrap(),
            b"data"
        );
        // The same expired reference must not publish a file if the crash was
        // before the rename. Preserve the stamp and inode from the first recovery.
        let (data, config) = h.stop().await;
        let temp = interrupt_publication(data.path(), job, expired);
        let archive = root.join("archive");
        std::fs::rename(archive.join("invoice.txt"), archive.join(temp)).unwrap();
        let h = Harness::open(data, config);
        wait_for_ready(&h.app).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let result = h
                    .auth_data(get(&format!("{JOBS}/{job}"), Some(session)))
                    .await;
                let item = &result["items"][0];
                match item["status"].as_str() {
                    Some("failed") => {
                        assert_eq!(item["error"], "changed", "{result}");
                        break;
                    }
                    Some("done") => panic!("published expired backup: {result}"),
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .unwrap();
        let (data, _) = h.stop().await;
        assert_eq!(std::fs::read_dir(archive).unwrap().count(), 0);
        let db = rusqlite::Connection::open(data.path().join("auth/instance.sqlite3")).unwrap();
        assert!(
            db.query_row(
                "SELECT pending IS NULL FROM attachment_export_items WHERE job=?",
                [job],
                |row| row.get::<_, bool>(0)
            )
            .unwrap()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn mail_backup_survives_removal_and_revokes_body_and_streams_per_session() {
    let _guard = POLICY.lock().await;
    let root = instance_dir();
    let h = Harness::configured(&[("MAILX_EXPORT_DIR", root.path().to_str().unwrap())]);
    let s = setup_owner(&h).await;
    let (account, seen) = create_pop3_account(&h, &s, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (data, config) = h.stop().await;
    let rounds = pop3_rounds(&seen);
    let raw = sample();
    seen.deliver(fake_pop3::TestMessage::new("example", &raw));
    seen.deliver(fake_pop3::TestMessage::new(
        "other",
        "From: another@example.test\r\nSubject: Another\r\n\r\nFrom elsewhere\r\n",
    ));
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    wait_for_pop3_round(&seen, rounds).await;
    let (second, _) = h.issued_session(login(json!({}))).await;
    let impact = json!({"accountId":account,"change":"remove"});
    let before = rpc(&h, &s, "mail_backup_impact", impact.clone()).await;
    assert_eq!(before["unprotected"], 2, "{before}");
    let folder = backup(&h, &s, &account, 0).await;
    let legacy = h
        .send(s.post(
            "/api/v1/rpc/folders_backup_to_local",
            json!({"folderId":folder}),
        ))
        .await;
    assert_eq!(body_json(legacy).await["error"]["code"], "unsupported");
    for (name, payload) in [
        ("folders_offline_status", json!({})),
        ("folders_offline_estimate", json!({"folderId":folder})),
        ("folders_offline_download", json!({"folderId":folder})),
        ("folders_offline_retry", json!({"accountId":account})),
        (
            "folders_preferences_set",
            json!({"folderId":folder,"hidden":true,"keepOffline":false}),
        ),
        (
            "folders_preferences_set",
            json!({"folderId":folder,"keepOffline":null}),
        ),
        ("mail_backup_reading_cache", json!({"accountId":account})),
    ] {
        let result = h
            .send(s.post(&format!("/api/v1/rpc/{name}"), payload))
            .await;
        assert_eq!(
            body_json(result).await["error"]["code"],
            "unsupported",
            "{name}"
        );
    }
    let folders = rpc(&h, &s, "folders_list", json!({"accountId":account})).await;
    let inbox = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == folder)
        .unwrap();
    // False is omitted from Folder's JSON representation.
    assert!(inbox.get("hidden").is_none());
    backup(&h, &second, &account, 2).await;
    let scope = rpc(&h, &s, "mail_backup_scope", json!({"accountId":account})).await;
    let selection = json!({"accountId":account,"mailboxSourceId":scope["mailboxSourceId"],"binding":scope["binding"],"folderIds":[folder]});
    let change = |action: &str, version: i64| json!({"version":version,"selection":selection,"requestId":Uuid::new_v4(),"action":action});
    let enable = change("enable", 0);
    let automatic = rpc(&h, &s, "mail_backup_update_policy", enable.clone()).await;
    assert_eq!(
        automatic,
        rpc(&h, &second, "mail_backup_update_policy", enable).await
    );
    rpc(&h, &second, "mail_backup_update_policy", change("pause", 1)).await;
    let policy = rpc(&h, &s, "mail_backup_policy", json!({"accountId":account})).await;
    assert_eq!(policy["state"], "paused");
    let stale = h
        .send(s.post(
            "/api/v1/rpc/mail_backup_update_policy",
            change("disable", 1),
        ))
        .await;
    assert_eq!(body_json(stale).await["error"]["code"], "conflict");
    rpc(&h, &s, "mail_backup_update_policy", change("resume", 2)).await;
    rpc(
        &h,
        &second,
        "mail_backup_update_policy",
        change("disable", 3),
    )
    .await;
    let coverage = rpc(
        &h,
        &s,
        "mail_backup_coverage",
        json!({"selection":selection,"offset":0}),
    )
    .await;
    assert_eq!(coverage["protectedCopies"], 2);
    let (old, _) = history(&h, &s, &folder, false).await;
    let (path, _) = open(&h, &s, &second, &old).await;
    let after = rpc(&h, &s, "mail_backup_impact", impact).await;
    assert_eq!(after["protected"], 2);
    let remove = |arg: &Value| json!({"request":{"accountId":account,"expectedRevision":1,"confirmAuthoritativeDestroy":true},"backupConfirmation":arg["confirmation"]});
    assert_eq!(
        body_json(
            h.send(second.post("/api/v1/rpc/accounts_remove", remove(&before)))
                .await
        )
        .await["error"]["code"],
        "conflict"
    );
    rpc(&h, &second, "accounts_remove", remove(&after)).await;
    assert_eq!(
        h.send(get(&path, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    let (data, config) = h.stop().await;
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    let (key, query) = history(&h, &s, &folder, true).await;
    let (doc, index) = open(&h, &s, &second, &key).await;
    let (other, _) = open(&h, &second, &s, &key).await;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let job = attachment_export::transfer(&h, &s, root.path(), &key, &index, &old).await;
    let download = |user: &Session, selection: Value, id: Uuid| {
        user.post(DOWNLOAD, json!({"requestId":id,"selection":selection}))
    };
    let eml = json!({"kind":"eml","copy":key});
    let file = json!({"kind":"attachment","copy":key,"index":index});
    assert_eq!(
        bytes(h.send(download(&s, file, Uuid::new_v4())).await).await,
        b"data"
    );
    let mbox = json!({"kind":"mbox","query":query});
    let id = rpc(&h, &s, "mail_backup_prepare_mbox", query).await["requestId"].clone();
    let url = format!("/api/v1/mail-backups/mbox/{}", id.as_str().unwrap());
    assert_eq!(
        h.send(get(&url, Some(&second))).await.status(),
        StatusCode::NOT_FOUND
    );
    let output = bytes(h.send(get(&url, Some(&s))).await).await;
    assert_eq!(
        h.send(get(&url, Some(&s))).await.status(),
        StatusCode::NOT_FOUND
    );
    let text = String::from_utf8(output).unwrap();
    assert_eq!(text.lines().filter(|l| l.starts_with("From ")).count(), 2);
    assert!(text.contains(">From elsewhere") && text.contains("invoice.txt"));
    assert_eq!(
        rpc(&h, &s, "mail_backup_export_status", json!({"requestId":id})).await,
        json!({"state":"complete","sent":2,"total":2})
    );
    let dropped = Uuid::new_v4();
    let mut stream = h
        .send(download(&s, mbox.clone(), dropped))
        .await
        .into_body();
    stream.frame().await.unwrap().unwrap();
    drop(stream);
    assert_eq!(
        rpc(
            &h,
            &s,
            "mail_backup_export_status",
            json!({"requestId":dropped})
        )
        .await,
        json!({"state":"interrupted","sent":1,"total":2})
    );
    let mut stream = h.send(download(&s, mbox, Uuid::new_v4())).await.into_body();
    stream.frame().await.unwrap().unwrap();
    h.auth_data(s.post("/api/v1/auth/logout", json!({}))).await;
    assert!(stream.frame().await.unwrap().is_err());
    drop(stream);
    assert_eq!(
        h.send(get(&doc, None)).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(h.send(get(&other, None)).await.status(), StatusCode::OK);
    assert_eq!(
        bytes(h.send(download(&second, eml, Uuid::new_v4())).await).await,
        raw.as_bytes()
    );
    assert_eq!(
        seen.commands()
            .iter()
            .filter(|cmd| cmd.starts_with("RETR "))
            .count(),
        2
    );

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    attachment_export::verify_recovery(h, &second, root.path(), &job, &old).await;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // A configured export directory cannot enable transfers on unsupported targets.
        let settings = h
            .auth_data(get("/api/v1/attachment-exports/settings", Some(&second)))
            .await;
        assert_eq!(settings["supported"], false);
        h.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn automatic_backup_before_login_respects_pause_across_restarts() {
    let _guard = POLICY.lock().await;
    let h = Harness::new();
    let owner = setup_owner(&h).await;
    let (account, seen) = create_pop3_account(&h, &owner, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (device, _) = h.issued_session(login(json!({}))).await;
    let scope_req = json!({"accountId":account});
    let update = |scope: &Value, action: &str, version: i64| json!({"requestId":Uuid::new_v4(),"version":version,"action":action,"selection":{"accountId":account,"mailboxSourceId":scope["mailboxSourceId"],"binding":scope["binding"],"folderIds":[scope["folders"][0]["id"]]}});
    let scope = rpc(&h, &owner, "mail_backup_scope", scope_req.clone()).await;
    let id = rpc(
        &h,
        &owner,
        "mail_backup_update_policy",
        update(&scope, "enable", 0),
    )
    .await;
    let run = json!({"runId":id});
    for user in [&owner, &device] {
        assert_eq!(
            rpc(&h, user, "mail_backup_run", run.clone()).await["id"],
            id
        );
    }
    h.auth_data(owner.post(
        "/api/v1/auth/sessions/revoke-others",
        json!({"password":PASSWORD}),
    ))
    .await;
    assert_eq!(
        h.send(device.post("/api/v1/rpc/mail_backup_run", run))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    h.auth_data(owner.post("/api/v1/auth/logout", json!({})))
        .await;
    let mut h = h;
    for (name, paused) in [("first", false), ("second", true)] {
        let (data, config) = h.stop().await;
        let completed = pop3_rounds(&seen);
        seen.deliver(fake_pop3::TestMessage::new(name, &sample()));
        h = Harness::open(data, config);
        wait_for_ready(&h.app).await;
        wait_for_pop3_round(&seen, completed).await;
        let observed = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let core = &h.runtime().core;
                let policy = core.mail_backup_policy(&account).unwrap();
                let copies = core.mail_backup_sources().unwrap()[0].copies;
                assert_eq!(policy.state, if paused { "paused" } else { "enabled" });
                if copies == 1 && policy.pending == u32::from(paused) {
                    break policy.latest_run.unwrap();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let (browser, _) = h.issued_session(login(json!({}))).await;
        let read = rpc(&h, &browser, "mail_backup_policy", scope_req.clone()).await;
        assert_eq!(read["latestRun"], observed);
        let scope = rpc(&h, &browser, "mail_backup_scope", scope_req.clone()).await;
        let (action, version) = if paused { ("resume", 2) } else { ("pause", 1) };
        rpc(
            &h,
            &browser,
            "mail_backup_update_policy",
            update(&scope, action, version),
        )
        .await;
        h.auth_data(browser.post("/api/v1/auth/logout", json!({})))
            .await;
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        while h.runtime().core.mail_backup_sources().unwrap()[0].copies != 2 {
            tokio::time::sleep(Duration::from_millis(15)).await
        }
    })
    .await
    .unwrap();
    assert_eq!(
        seen.commands()
            .iter()
            .filter(|c| c.starts_with("RETR "))
            .count(),
        2
    );
    h.stop().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn one_history_choice_wins_and_survives_a_restart_without_starting_work() {
    let _guard = POLICY.lock().await;
    let h = Harness::new();
    let s = setup_owner(&h).await;
    let (account, seen) = create_pop3_account(&h, &s, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (other, _) = h.issued_session(login(json!({}))).await;
    let req = json!({"accountId":account});
    let scope = rpc(&h, &s, "mail_backup_scope", req.clone()).await;
    rpc(&h,&s,"mail_backup_start",json!({"requestId":Uuid::new_v4(),"selection":{"accountId":account,"mailboxSourceId":scope["mailboxSourceId"],"binding":null,"folderIds":[scope["folders"][0]["id"]]}})).await;
    let before = rpc(&h, &s, "mail_backup_scope", req.clone()).await;
    let impact = rpc(
        &h,
        &s,
        "mail_backup_impact",
        json!({"accountId":account,"change":"replace"}),
    )
    .await;
    let config = h.auth_data(get("/api/v1/accounts", Some(&s))).await;
    let port = &config[0]["pop3"]["port"];
    let update = json!({"request":{"accountId":account,"expectedRevision":1,"connection":{
        "emailAddress":"owner@example.test","providerId":null,"backend":"pop3","pop3":{"host":"127.0.0.1","port":port,"tls":"none","username":"changed"},
        "authentication":{"kind":"password","mode":"pop3","password":{"action":"replace","value":PASSWORD}},"route":{"kind":"direct"}}},"backupConfirmation":impact["confirmation"]});
    rpc(&h, &s, "accounts_update_connection", update).await;
    let next = rpc(&h, &s, "mail_backup_scope", req.clone()).await;
    assert!(next["binding"].is_null());
    let options = &next["destinations"];
    assert_eq!(options["previousSourceId"], before["binding"]["sourceId"]);
    let choice = json!({"accountId":account,"mailboxSourceId":next["mailboxSourceId"],"requestId":Uuid::new_v4(),"previousSourceId":options["previousSourceId"],"history":options["candidates"][0]});
    let mut stale = choice.clone();
    stale["requestId"] = json!(Uuid::new_v4());
    stale["history"] = Value::Null;
    let chosen = rpc(&h, &s, "mail_backup_choose", choice.clone()).await;
    assert_eq!(chosen["collectionId"], before["binding"]["collectionId"]);
    let (data, config) = h.stop().await;
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    assert_eq!(rpc(&h, &other, "mail_backup_choose", choice).await, chosen);
    let failed = h
        .send(other.post("/api/v1/rpc/mail_backup_choose", stale))
        .await;
    assert_eq!(body_json(failed).await["error"]["code"], "conflict");
    let sources = rpc(&h, &s, "mail_backup_sources", json!({})).await;
    assert_eq!(sources.as_array().unwrap().len(), 2);
    assert!(sources[0]["latestRun"].is_null());
    assert_eq!(rpc(&h, &s, "mail_backup_policy", req).await["state"], "off");
    assert!(
        seen.commands()
            .iter()
            .all(|command| !command.starts_with("RETR "))
    );
    h.stop().await;
}
async fn settled(h: &Harness, s: &Session) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let batches = rpc(h, s, "mail_backup_batches", json!({})).await;
            if batches[0]["running"] == false {
                return batches[0].clone();
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn trash_restore_uses_an_owner_manifest_and_revokes_old_read_grants() {
    let _guard = POLICY.lock().await;
    // The in-process router serves /body only in single-origin mode.
    let h = Harness::configured(&[]);
    let s = setup_owner(&h).await;
    let (account, seen) = create_pop3_account(&h, &s, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (data, config) = h.stop().await;
    let rounds = pop3_rounds(&seen);
    seen.deliver(fake_pop3::TestMessage::new("example", &sample()));
    seen.deliver(fake_pop3::TestMessage::new(
        "plain",
        "From: another@example.test\r\nSubject: Another\r\n\r\nFrom elsewhere\r\n",
    ));
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    wait_for_pop3_round(&seen, rounds).await;
    let (other, _) = h.issued_session(login(json!({}))).await;
    let folder = backup(&h, &s, &account, 0).await;
    let (key, query) = history(&h, &s, &folder, false).await;
    let (path, _) = open(&h, &s, &other, &key).await;
    let p = rpc(
        &h,
        &s,
        "mail_backup_cleanup_preview",
        json!({"scope":{"kind":"all"},"action":"trash"}),
    )
    .await;
    assert_eq!(p["present"], 2, "{p}");
    let decision = json!({"id":p["id"],"version":p["version"],"action":"trash","present":true,"deleted":false,"unknown":false,"count":2,"adjust":false});
    let denied = h
        .send(other.post("/api/v1/rpc/mail_backup_cleanup_confirm", decision.clone()))
        .await;
    assert_eq!(body_json(denied).await["error"]["code"], "conflict");
    assert_eq!(
        rpc(&h, &s, "mail_backup_cleanup_confirm", decision.clone()).await,
        p["id"]
    );
    let batch = settled(&h, &s).await;
    assert_eq!(batch["moved"], 2, "{batch}");
    assert_eq!(batch["releasedBytes"], 0);
    assert_eq!(
        rpc(&h, &s, "mail_backup_library", query).await["items"],
        json!([])
    );
    assert_ne!(h.send(get(&path, None)).await.status(), StatusCode::OK);
    let impact = rpc(
        &h,
        &s,
        "mail_backup_impact",
        json!({"accountId":account,"change":"remove"}),
    )
    .await;
    assert_eq!(impact["unprotected"], 2);
    rpc(&h,&s,"accounts_remove",json!({"request":{"accountId":account,"expectedRevision":1,"confirmAuthoritativeDestroy":true},"backupConfirmation":impact["confirmation"]})).await;
    let (data, config) = h.stop().await;
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    assert_eq!(
        rpc(&h, &s, "mail_backup_cleanup_confirm", decision).await,
        batch["id"]
    );
    let restore = json!({"id":batch["id"],"version":batch["version"],"requestId":Uuid::new_v4()});
    for _ in 0..2 {
        rpc(&h, &other, "mail_backup_restore", restore.clone()).await;
        assert_eq!(settled(&h, &s).await["restored"], 2);
    }
    let (after, _) = history(&h, &s, &folder, true).await;
    assert_eq!(after["copyId"], key["copyId"]);
    assert_ne!(after["version"], key["version"]);
    open(&h, &s, &other, &after).await;
    assert_eq!(
        seen.commands()
            .iter()
            .filter(|c| c.starts_with("RETR "))
            .count(),
        2
    );
    h.stop().await;
}
#[tokio::test]
async fn retention_and_permanent_cleanup_use_distinct_session_bound_previews() {
    let _guard = POLICY.lock().await;
    let h = Harness::configured(&[]);
    let s = setup_owner(&h).await;
    let (account, seen) = create_pop3_account(&h, &s, None).await;
    wait_for_pop3_round(&seen, 0).await;
    let (data, config) = h.stop().await;
    let rounds = pop3_rounds(&seen);
    seen.deliver(fake_pop3::TestMessage::new("example", &sample()));
    seen.deliver(fake_pop3::TestMessage::new(
        "plain",
        "From: another@example.test\r\nSubject: Another\r\n\r\nFrom elsewhere\r\n",
    ));
    let h = Harness::open(data, config);
    wait_for_ready(&h.app).await;
    wait_for_pop3_round(&seen, rounds).await;
    let (other, _) = h.issued_session(login(json!({}))).await;
    let folder = backup(&h, &s, &account, 0).await;
    let (key, query) = history(&h, &s, &folder, false).await;
    let (path, _) = open(&h, &s, &other, &key).await;
    // Even a confirmed ordinary permanent deletion cannot address a copy.
    let ordinary = h
        .send(s.post(
            "/api/v1/rpc/emails_delete",
            json!({
                "emailIds":[key["copyId"]],"confirmedPermanent":true,"partial":false
            }),
        ))
        .await;
    let denied = body_json(ordinary).await;
    assert_eq!(denied["error"]["code"], "notFound", "{denied}");
    assert_eq!(h.send(get(&path, None)).await.status(), StatusCode::OK);
    let first = rpc(&h, &s, "mail_backup_retention", json!({})).await;
    assert_eq!(first["settings"]["days"], 0);
    let choice = json!({"days":7,"version":first["settings"]["version"]});
    let p = rpc(&h, &s, "mail_backup_retention_preview", choice.clone()).await;
    let q = rpc(&h, &other, "mail_backup_retention_preview", choice).await;
    let approve = |p: &Value| json!({"id":p["id"],"days":7,"version":p["version"]});
    let denied = h
        .send(other.post("/api/v1/rpc/mail_backup_retention_confirm", approve(&p)))
        .await;
    assert_eq!(body_json(denied).await["error"]["code"], "conflict");
    let result = rpc(&h, &s, "mail_backup_retention_confirm", approve(&p)).await;
    assert_eq!(result["days"], 7);
    let denied = h
        .send(other.post("/api/v1/rpc/mail_backup_retention_confirm", approve(&q)))
        .await;
    assert_eq!(body_json(denied).await["error"]["code"], "conflict");
    for (action, scope) in [("trash", json!({"kind":"all"})), ("permanent", Value::Null)] {
        let scope = if scope.is_null() {
            let old = settled(&h, &s).await;
            assert_eq!(old["remaining"], 2);
            json!({"kind":"trashBatch","batchId":old["id"],"version":old["version"]})
        } else {
            scope
        };
        let p = rpc(
            &h,
            &s,
            "mail_backup_cleanup_preview",
            json!({"scope":scope,"action":action}),
        )
        .await;
        assert_eq!(p["present"], 2);
        let decision = json!({"id":p["id"],"version":p["version"],"action":action,"present":true,"deleted":false,"unknown":false,"count":2,"adjust":false});
        rpc(&h, &s, "mail_backup_cleanup_confirm", decision).await;
    }
    let done = settled(&h, &s).await;
    assert_eq!(done["deleted"], 2);
    assert_eq!(done["releasedBytes"], 0);
    assert_ne!(h.send(get(&path, None)).await.status(), StatusCode::OK);
    assert_eq!(
        rpc(&h, &s, "mail_backup_library", query).await["items"],
        json!([])
    );
    assert_eq!(
        seen.commands()
            .iter()
            .filter(|c| c.starts_with("RETR "))
            .count(),
        2
    );
    h.stop().await;
}
