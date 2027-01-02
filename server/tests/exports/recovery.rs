//! A stale journal must not take over a directory entry saved by a later request.
use super::*;
use rusqlite::{Connection, params};

async fn setup(root: &Path) -> (Harness, Session, Value, Value, Value) {
    let h = Harness::with_exports(Some(root));
    let s = h.register_owner().await;
    let a = folder(&h, &s, "A").await;
    let b = folder(&h, &s, "B").await;
    let req = source(&h, &s).await;
    call(
        &h,
        &s,
        Method::PATCH,
        "settings",
        Some(json!({"revision":0,"enabled":true,"folder":a,"independent":false})),
    )
    .await;
    (h, s, a, b, req)
}
async fn submit(h: &Harness, s: &Session, req: &mut Value, folders: Option<Value>) -> Value {
    req["requestId"] = json!(Uuid::new_v4().to_string());
    if let Some(folders) = folders {
        req["folders"] = folders;
    } else {
        req.as_object_mut().unwrap().remove("folders");
    }
    call(h, s, Method::POST, "jobs", Some(req.clone())).await;
    let rows = wait(h, s, &req["requestId"]).await;
    assert_eq!(rows[0]["status"], "done", "{rows}");
    rows[0].clone()
}

// Recreate the committed journal and old owner between rename and registration.
fn interrupt_after_rename(h: &Harness, job: &str, id: i64, previous: Option<i64>) {
    let mut db = Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
    let tx = db.transaction().unwrap();
    let sql = "SELECT json_object('temp',?,'parent',l.parent,'name',l.name,'kind',l.kind,
        'stamp',json_object('size',f.size,'digest',f.digest,'identity',l.identity))
        FROM attachment_export_locations l JOIN attachment_export_files f ON l.file=f.id WHERE l.id=?";
    let temp = format!(".mailx-{}", Uuid::new_v4());
    let journal: String = tx.query_row(sql, params![temp, id], |r| r.get(0)).unwrap();
    let update = "UPDATE attachment_export_items SET status='failed',error='unverified',
        location=NULL,kind=NULL,name=NULL,pending=? WHERE job=? AND location=?";
    assert_eq!(tx.execute(update, params![journal, job, id]).unwrap(), 1);
    tx.execute("DELETE FROM attachment_export_locations WHERE id=?", [id])
        .unwrap();
    if let Some(old) = previous {
        tx.execute(
            "UPDATE attachment_export_locations SET removed=NULL WHERE id=?",
            [old],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn interrupt_delete(h: &Harness, location: &Value) -> i64 {
    let id = location.as_i64().unwrap();
    let db = Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
    db.execute(
        "UPDATE attachment_export_locations SET removing=? WHERE id=?",
        params![format!(".mailx-{}", Uuid::new_v4()), id],
    )
    .unwrap();
    id
}

async fn retry(h: &Harness, s: &Session, job: &str) -> Value {
    call(
        h,
        s,
        Method::POST,
        &format!("jobs/{job}/retry"),
        Some(json!({})),
    )
    .await;
    wait(h, s, &json!(job)).await[0].clone()
}

#[tokio::test]
async fn attachment_export_shelved_name_protects_a_later_manual_link() {
    let root = test_support::instance_dir();
    let (h, s, a, b, mut req) = setup(root.path()).await;
    submit(&h, &s, &mut req, Some(json!([b]))).await;
    let original = submit(&h, &s, &mut req, None).await;
    let job = req["requestId"].as_str().unwrap().to_owned();
    let path = root.path().join("A/invoice.txt");
    let inode = path.metadata().unwrap().ino();
    interrupt_after_rename(&h, &job, original["location"].as_i64().unwrap(), None);
    let selected = json!({"itemIds":[original["id"]]});
    call(
        &h,
        &s,
        Method::POST,
        &format!("jobs/{job}/shelve"),
        Some(selected.clone()),
    )
    .await;
    std::fs::remove_file(&path).unwrap();
    let manual = submit(&h, &s, &mut req, Some(json!([a]))).await;
    assert_eq!(manual["name"], "invoice (1).txt");
    let named = root.path().join("A/invoice (1).txt");
    assert_eq!(named.metadata().unwrap().ino(), inode);
    call(
        &h,
        &s,
        Method::POST,
        &format!("jobs/{job}/unshelve"),
        Some(selected),
    )
    .await;
    assert_eq!(retry(&h, &s, &job).await["error"], "unverified");
    assert!(!path.exists());
    assert_eq!(std::fs::read(named).unwrap(), b"data");
    assert_eq!(
        wait(&h, &s, &req["requestId"]).await[0]["location"],
        manual["location"]
    );
    let preview = call(
        &h,
        &s,
        Method::POST,
        "migrations/preview",
        Some(json!({"revision":1,"folder":b,"independent":false})),
    )
    .await;
    assert_eq!(preview["count"], 0);
}

#[tokio::test]
async fn attachment_export_missing_quarantine_never_unlinks_a_newer_record() {
    for linked in [false, true] {
        let root = test_support::instance_dir();
        let (h, s, a, b, mut req) = setup(root.path()).await;
        if linked {
            submit(&h, &s, &mut req, Some(json!([b]))).await;
        }
        let first = submit(&h, &s, &mut req, None).await;
        let id = interrupt_delete(&h, &first["location"]);
        let path = root.path().join("A/invoice.txt");
        let original = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let manual = submit(&h, &s, &mut req, Some(json!([a]))).await;
        assert_eq!(manual["name"], "invoice (1).txt");
        let path = root.path().join("A/invoice (1).txt");
        assert_eq!(
            path.metadata().unwrap().ino() == original.metadata().unwrap().ino(),
            linked
        );
        let old = call(&h, &s, Method::POST, "files/verify", Some(json!({"id":id}))).await;
        assert_eq!(old["recovery"], "missing");
        let proof = json!({"password":"correct horse battery"});
        let payload = json!({"ids":[id],"last":[id],"interrupted":[id],"proof":proof});
        assert!(
            call(&h, &s, Method::POST, "files/delete", Some(payload)).await[0]["error"].is_null()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"data");
        let current = call(
            &h,
            &s,
            Method::POST,
            "files/verify",
            Some(json!({"id":manual["location"]})),
        )
        .await;
        assert!(current["problem"].is_null());
    }
}

#[tokio::test]
async fn attachment_export_renamed_default_requires_a_fresh_selection() {
    let root = test_support::instance_dir();
    let (h, s, _, _, mut req) = setup(root.path()).await;
    let old = root.path().join("A");
    let new = root.path().join("a");
    std::fs::rename(&old, &new).unwrap();
    let settings = call(&h, &s, Method::GET, "settings", None).await;
    assert!(
        matches!(settings["problem"].as_str(), Some("offline" | "changed")),
        "{settings}"
    );
    for _ in 0..2 {
        req["requestId"] = json!(Uuid::new_v4().to_string());
        let res = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/jobs",
                Some(&s),
                Some(req.clone()),
            ))
            .await;
        assert!(matches!(
            res.status(),
            StatusCode::CONFLICT | StatusCode::SERVICE_UNAVAILABLE
        ));
    }
    assert_eq!(std::fs::read_dir(&new).unwrap().count(), 0);
    std::fs::rename(new, old).unwrap();
    submit(&h, &s, &mut req, None).await;
}

#[tokio::test]
async fn attachment_export_case_rename_cannot_authorize_stale_cleanup() {
    let root = test_support::instance_dir();
    let (h, s, _, b, mut req) = setup(root.path()).await;
    let original = submit(&h, &s, &mut req, None).await;
    let (migration, migrated) = migrate_to_b(&h, &s, b).await;
    let path = root.path().join("a/invoice.txt");
    std::fs::rename(root.path().join("A"), root.path().join("a")).unwrap();
    let list = call(&h, &s, Method::GET, "directories", None).await;
    let a = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == "a")
        .unwrap()["id"]
        .clone();
    let inode = path.metadata().unwrap().ino();
    std::fs::remove_file(&path).unwrap();
    req["revision"] = json!(2);
    let manual = submit(&h, &s, &mut req, Some(json!([a]))).await;
    assert_eq!(path.metadata().unwrap().ino(), inode);
    for spelling in ["a", "A"] {
        if spelling == "A" {
            std::fs::rename(root.path().join("a"), root.path().join("A")).unwrap();
        }
        let review = call(
            &h,
            &s,
            Method::POST,
            "files/preview-delete",
            Some(json!({"ids":[manual["location"],migrated[0]["location"]]})),
        )
        .await;
        assert_eq!(
            review["last"],
            json!([manual["location"], migrated[0]["location"]])
        );
        let response = h
        .send(request_json(
            Method::POST,
            &format!("/api/v1/attachment-exports/migrations/{migration}/cleanup"),
            Some(&s),
            Some(
                json!({"ids":[original["location"]],"proof":{"password":"correct horse battery"}}),
            ),
        ))
        .await;
        if response.status() != StatusCode::CONFLICT {
            let body = body_json(response).await;
            assert!(
                matches!(
                    body["data"][0]["error"].as_str(),
                    Some("offline" | "changed")
                ),
                "{body}"
            );
        }
        assert_eq!(
            std::fs::read(root.path().join(spelling).join("invoice.txt")).unwrap(),
            b"data"
        );
    }
}

#[tokio::test]
async fn attachment_export_core_file_names_allow_non_ascii_whitespace() {
    let root = test_support::instance_dir();
    let h = Harness::with_exports(Some(root.path()));
    let s = h.register_owner().await;
    let folder = folder(&h, &s, "A").await;
    let name = "　发票.pdf";
    let mut req = named_source(&h, &s, name).await;
    call(
        &h,
        &s,
        Method::PATCH,
        "settings",
        Some(json!({"revision":0,"folder":folder,"enabled":true,"independent":false})),
    )
    .await;
    let first = submit(&h, &s, &mut req, None).await;
    assert_eq!(first["base"], name);
    assert_eq!(
        submit(&h, &s, &mut req, None).await["location"],
        first["location"]
    );
    let path = root.path().join("A").join(name);
    assert_eq!(std::fs::read(&path).unwrap(), b"data");
    let ids = json!([first["location"]]);
    let deleted = call(
        &h,
        &s,
        Method::POST,
        "files/delete",
        Some(json!({"ids":ids,"last":ids,"proof":{"password":"correct horse battery"}})),
    )
    .await;
    assert!(deleted[0]["error"].is_null());
    assert!(!path.exists());
}

#[tokio::test]
async fn attachment_export_offline_retry_distinguishes_disabled_and_finished() {
    let root = test_support::instance_dir();
    let share = root.path().join("share");
    std::fs::create_dir(&share).unwrap();
    let (h, s, a, _, mut req) = setup(&share).await;
    let row = submit(&h, &s, &mut req, None).await;
    std::fs::rename(&share, root.path().join("offline")).unwrap();
    let retry = format!("jobs/{}/retry", req["requestId"].as_str().unwrap());
    let selection = json!({"itemIds":[row["id"]]});
    let res = call(&h, &s, Method::POST, &retry, Some(selection.clone())).await;
    assert_eq!(
        (res["changed"].as_i64(), res["skipped"].as_i64()),
        (Some(0), Some(1))
    );
    let db = Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
    db.execute(
        "UPDATE attachment_export_items SET status='failed',error='storage' WHERE id=?",
        [row["id"].as_i64().unwrap()],
    )
    .unwrap();
    let offline = h
        .send(request_json(
            Method::POST,
            &format!("/api/v1/attachment-exports/{retry}"),
            Some(&s),
            Some(selection.clone()),
        ))
        .await;
    assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        db.query_row(
            "SELECT status FROM attachment_export_items WHERE id=?",
            [row["id"].as_i64().unwrap()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "failed"
    );
    call(
        &h,
        &s,
        Method::PATCH,
        "settings",
        Some(json!({"revision":1,"enabled":false,"folder":a,"independent":false})),
    )
    .await;
    let conflict = h
        .send(request_json(
            Method::POST,
            &format!("/api/v1/attachment-exports/{retry}"),
            Some(&s),
            Some(selection),
        ))
        .await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
}

async fn migrate_to_b(h: &Harness, s: &Session, b: Value) -> (String, Value) {
    let dest = json!({"revision":1,"folder":b,"independent":false});
    let plan = call(h, s, Method::POST, "migrations/preview", Some(dest.clone())).await;
    let migration = Uuid::new_v4().to_string();
    call(
        h,
        s,
        Method::POST,
        "migrations",
        Some(json!({"requestId":migration,"destination":dest,"token":plan["token"]})),
    )
    .await;
    let migrated = wait(h, s, &json!(migration)).await;
    (migration, migrated)
}

#[tokio::test]
async fn attachment_export_interrupted_reoccupation_invalidates_old_authorizations() {
    for independent in [false, true] {
        let root = test_support::instance_dir();
        let (h, s, a, b, mut req) = setup(root.path()).await;
        let prior = submit(&h, &s, &mut req, None).await["location"]
            .as_i64()
            .unwrap();
        let (migration, _) = migrate_to_b(&h, &s, b.clone()).await;
        let path = root.path().join("A/invoice.txt");
        std::fs::remove_file(&path).unwrap();
        if independent {
            call(
                &h,
                &s,
                Method::PATCH,
                "settings",
                Some(json!({"revision":2,"folder":b,"enabled":true,"independent":true})),
            )
            .await;
        }
        req["revision"] = json!(if independent { 3 } else { 2 });
        let manual = submit(&h, &s, &mut req, Some(json!([a]))).await;
        let job = req["requestId"].as_str().unwrap();
        assert_eq!(
            path.metadata().unwrap().ino()
                == root.path().join("B/invoice.txt").metadata().unwrap().ino(),
            !independent
        );
        interrupt_after_rename(&h, job, manual["location"].as_i64().unwrap(), Some(prior));
        let proof = json!({"password":"correct horse battery"});
        let selected = json!({"itemIds":[manual["id"]]});
        for action in [None, Some("shelve")] {
            if let Some(action) = action {
                call(
                    &h,
                    &s,
                    Method::POST,
                    &format!("jobs/{job}/{action}"),
                    Some(selected.clone()),
                )
                .await;
            }
            let result = call(
                &h,
                &s,
                Method::POST,
                &format!("migrations/{migration}/cleanup"),
                Some(json!({"ids":[prior],"proof":proof})),
            )
            .await;
            assert_eq!(result[0]["error"], "unverified", "{result}");
            assert_eq!(std::fs::read(&path).unwrap(), b"data");
            let result = call(
                &h,
                &s,
                Method::POST,
                "files/delete",
                Some(json!({"ids":[prior],"last":[],"proof":proof})),
            )
            .await;
            assert_eq!(result[0]["error"], "unverified");
        }
        for action in ["unshelve", "retry"] {
            call(
                &h,
                &s,
                Method::POST,
                &format!("jobs/{job}/{action}"),
                Some(selected.clone()),
            )
            .await;
        }
        let restored = wait(&h, &s, &json!(job)).await;
        assert_eq!(restored[0]["status"], "done", "{restored}");
        assert_ne!(restored[0]["location"], prior);
        // The worker commits "done" before releasing the exclusive file-operation lock.
        let payload = json!({"ids":[prior],"last":[],"proof":proof});
        let mut busy_count = 0;
        let mut last_busy = Value::Null;
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let response = h
                    .send(request_json(
                        Method::POST,
                        "/api/v1/attachment-exports/files/delete",
                        Some(&s),
                        Some(payload.clone()),
                    ))
                    .await;
                let status = response.status();
                let body = body_json(response).await;
                let error = &body["error"];
                assert_eq!(error["code"], "attachment_export", "{status} {body}");
                if status == StatusCode::SERVICE_UNAVAILABLE && error["field"] == "busy" {
                    busy_count += 1;
                    last_busy = body;
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    continue;
                }
                assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
                assert_eq!(error["field"], "missing", "{body}");
                break;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("old location delete timed out after {busy_count} busy responses: {last_busy}")
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"data");
        assert_eq!(std::fs::read_dir(root.path().join("A")).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn attachment_export_restored_manual_link_cannot_be_taken_by_default_retry() {
    let root = test_support::instance_dir();
    let (h, s, a, b, mut req) = setup(root.path()).await;
    submit(&h, &s, &mut req, Some(json!([b]))).await;
    let manual = submit(&h, &s, &mut req, Some(json!([a]))).await;
    let id = isolate_file(&h, &root.path().join("A"), &manual);
    let path = root.path().join("A/invoice.txt");
    let default = submit(&h, &s, &mut req, None).await;
    let job = req["requestId"].as_str().unwrap();
    interrupt_after_rename(&h, job, default["location"].as_i64().unwrap(), None);
    std::fs::remove_file(
        root.path()
            .join("A")
            .join(default["name"].as_str().unwrap()),
    )
    .unwrap();
    let proof = json!({"proof":{"password":"correct horse battery"}});
    let restored = call(
        &h,
        &s,
        Method::POST,
        &format!("files/{id}/restore"),
        Some(proof),
    )
    .await;
    assert!(restored[0]["error"].is_null(), "{restored}");
    let result = retry(&h, &s, job).await;
    let preview = call(
        &h,
        &s,
        Method::POST,
        "migrations/preview",
        Some(json!({"revision":1,"folder":b,"independent":false})),
    )
    .await;
    assert_eq!(preview["count"], 0, "{preview}");
    assert_eq!(result["error"], "unverified");
    assert_eq!(default["name"], "invoice (1).txt");
    assert_eq!(std::fs::read(path).unwrap(), b"data");
}

#[tokio::test]
async fn attachment_export_unfinished_operations_reserve_distinct_names() {
    // Two interrupted publishes, two deletes, and both mixed orders. Even
    // moving both entries away must not let a third request take their names.
    for deletes in [[false, false], [true, true], [false, true], [true, false]] {
        let root = test_support::instance_dir();
        let (h, s, a, b, mut req) = setup(root.path()).await;
        submit(&h, &s, &mut req, Some(json!([b]))).await;
        let inode = root.path().join("B/invoice.txt").metadata().unwrap().ino();
        let mut held = vec![];
        for (index, delete) in deletes.into_iter().enumerate() {
            let row = submit(&h, &s, &mut req, (index > 0).then(|| json!([a]))).await;
            let job = req["requestId"].as_str().unwrap().to_owned();
            let id = row["location"].as_i64().unwrap();
            let name = if index == 0 {
                "invoice.txt"
            } else {
                "invoice (1).txt"
            };
            assert_eq!(row["name"], name);
            let path = root.path().join("A").join(name);
            let moved = root.path().join(name);
            assert_eq!(path.metadata().unwrap().ino(), inode);
            if delete {
                interrupt_delete(&h, &row["location"]);
            } else {
                interrupt_after_rename(&h, &job, id, None);
            }
            std::fs::rename(&path, &moved).unwrap();
            held.push((delete, job, id, path, moved));
        }
        let third = submit(&h, &s, &mut req, Some(json!([a]))).await;
        assert_eq!(third["name"], "invoice (2).txt");
        for (delete, job, id, path, moved) in held {
            std::fs::rename(moved, &path).unwrap();
            if delete {
                let proof = json!({"proof":{"password":"correct horse battery"}});
                let restored = call(
                    &h,
                    &s,
                    Method::POST,
                    &format!("files/{id}/restore"),
                    Some(proof),
                )
                .await;
                assert!(restored[0]["error"].is_null(), "{restored}");
            } else {
                assert_eq!(retry(&h, &s, &job).await["status"], "done");
            }
            assert_eq!(path.metadata().unwrap().ino(), inode);
        }
        let preview = call(
            &h,
            &s,
            Method::POST,
            "migrations/preview",
            Some(json!({"revision":1,"folder":b,"independent":false})),
        )
        .await;
        assert_eq!(preview["count"], 1);
        assert_eq!(std::fs::read_dir(root.path().join("A")).unwrap().count(), 3);
    }
}

fn isolate_file(h: &Harness, dir: &Path, row: &Value) -> i64 {
    let id = interrupt_delete(h, &row["location"]);
    let db = Connection::open(h.data.path().join("auth/instance.sqlite3")).unwrap();
    let held: String = db
        .query_row(
            "SELECT removing FROM attachment_export_locations WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    std::fs::rename(dir.join(row["name"].as_str().unwrap()), dir.join(held)).unwrap();
    id
}

#[tokio::test]
async fn attachment_export_reserved_names_also_block_directory_creation() {
    let root = test_support::instance_dir();
    let (h, s, a, b, mut req) = setup(root.path()).await;
    let row = submit(&h, &s, &mut req, None).await;
    let id = isolate_file(&h, &root.path().join("A"), &row);
    for name in ["invoice.txt", "INVOICE.TXT"] {
        let res = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/directories",
                Some(&s),
                Some(json!({"parent":a,"name":name})),
            ))
            .await;
        assert_eq!(res.status(), StatusCode::CONFLICT);
    }
    let other = call(
        &h,
        &s,
        Method::POST,
        "directories",
        Some(json!({"parent":b,"name":"invoice.txt"})),
    )
    .await;
    assert_eq!(other["path"], "B/invoice.txt");
    let proof = json!({"proof":{"password":"correct horse battery"}});
    let restored = call(
        &h,
        &s,
        Method::POST,
        &format!("files/{id}/restore"),
        Some(proof),
    )
    .await;
    assert!(restored[0]["error"].is_null(), "{restored}");
    assert_eq!(
        std::fs::read(root.path().join("A/invoice.txt")).unwrap(),
        b"data"
    );
}

#[tokio::test]
async fn attachment_export_reserved_names_cover_case_and_canonical_spelling() {
    for (first, second, expected) in [
        ("invoice.txt", "INVOICE.TXT", "INVOICE (1).TXT"),
        ("straße.txt", "STRAẞE.TXT", "STRAẞE (1).TXT"),
        ("café.txt", "CAFE\u{301}.txt", "CAFE\u{301} (1).txt"),
    ] {
        let root = test_support::instance_dir();
        let (h, s, a, _, _) = setup(root.path()).await;
        let row = submit(&h, &s, &mut named_source(&h, &s, first).await, None).await;
        let id = isolate_file(&h, &root.path().join("A"), &row);
        let response = h
            .send(request_json(
                Method::POST,
                "/api/v1/attachment-exports/directories",
                Some(&s),
                Some(json!({"parent":a,"name":second})),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let mut req = named_source(&h, &s, second).await;
        let numbered = submit(&h, &s, &mut req, Some(json!([a]))).await;
        assert_eq!(numbered["name"], expected);
        let proof = json!({"proof":{"password":"correct horse battery"}});
        let restored = call(
            &h,
            &s,
            Method::POST,
            &format!("files/{id}/restore"),
            Some(proof),
        )
        .await;
        assert!(restored[0]["error"].is_null(), "{restored}");
        let file = |name: &str| root.path().join("A").join(name).metadata().unwrap().ino();
        assert_ne!(file(first), file(expected));
    }
}
