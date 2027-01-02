//! Request ids, immutable job inputs, and per-destination progress.
use super::{settings::Settings, *};
use axum::extract::Path;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Submit {
    request_id: String,
    revision: i64,
    email_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<mailx_core::BackupCopyRef>,
    attachment_ids: Vec<String>,
    folders: Option<Vec<String>>,
}
#[derive(Clone)]
pub(super) struct Input {
    pub account: String,
    pub email: String,
    pub attachment: String,
    pub base: String,
    /// Display and search only. Never pass the sender's name to filesystem code.
    pub original: Option<String>,
    pub folder: String,
    pub follow: bool,
    pub independent: bool,
    pub source: Option<i64>,
}
pub(super) fn fingerprint(req: &impl Serialize) -> Result<String> {
    Ok(hex::encode(Sha256::digest(
        serde_json::to_vec(req).map_err(|_| Failure::Invalid)?,
    )))
}
pub(super) fn replay(db: &Connection, id: &str, key: &str) -> Result<bool> {
    if Uuid::parse_str(id).is_err() {
        return Err(Failure::Invalid);
    }
    let prior: Option<String> = db
        .query_row(
            "SELECT fingerprint FROM attachment_export_jobs WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    match prior {
        Some(old) if old != key => Err(Failure::Conflict),
        Some(_) => Ok(true),
        None => Ok(false),
    }
}
pub(super) fn enqueue(
    db: &Connection,
    id: &str,
    key: &str,
    items: &[Input],
    migration: bool,
) -> Result<()> {
    if items.is_empty() || items.len() > 1000 {
        return Err(Failure::Invalid);
    }
    let now = chrono::Utc::now().timestamp();
    db.execute(
        "DELETE FROM attachment_export_jobs WHERE finished < ?1 AND NOT EXISTS
         (SELECT 1 FROM attachment_export_items i WHERE i.job=attachment_export_jobs.id AND (i.pending IS NOT NULL OR i.error IS 'unverified'))",
        [now - 30 * 86400],
    )?;
    db.execute(
        "INSERT INTO attachment_export_jobs(id,fingerprint,created,migration) VALUES (?,?,?,?)",
        params![id, key, now, migration],
    )?;
    let mut stmt = db.prepare(
        "INSERT INTO attachment_export_items
        (job,account,email,attachment,base,folder,follow_default,independent,source,original)
        VALUES (?,?,?,?,?,?,?,?,?,?)",
    )?;
    for item in items {
        stmt.execute(params![
            id,
            item.account,
            item.email,
            item.attachment,
            item.base,
            item.folder,
            item.follow,
            item.independent,
            item.source,
            item.original
        ])?;
    }
    wake_job(db, id)?;
    Ok(())
}
fn wake_job(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM attachment_export_pauses WHERE folder='' OR folder IN
        (SELECT folder FROM attachment_export_items WHERE job=?1 AND status IN ('queued','cancelling')
         UNION SELECT l.folder FROM attachment_export_locations l JOIN attachment_export_items i
           ON i.source=l.id WHERE i.job=?1 AND i.status='queued')",
        [id],
    )?;
    Ok(())
}
fn unique(ids: &[String]) -> bool {
    !ids.is_empty()
        && ids.iter().all(|s| !s.is_empty())
        && ids.iter().collect::<HashSet<_>>().len() == ids.len()
}
pub(super) async fn submit(
    State(state): State<Arc<AppState>>,
    Extension(access): Extension<Access>,
    Json(req): Json<Submit>,
) -> Result<Response> {
    let runtime = state.ready_runtime().ok_or(Failure::Storage)?;
    let key = fingerprint(&req)?;
    let id = req.request_id.clone();
    let revision = req.revision;
    let email = req.email_id.clone();
    let backup = req.backup.clone();
    let follow = req.folders.is_none();
    let prepared = access
        .mount(move |service, _| {
            if service.db(|db| replay(db, &req.request_id, &key))? {
                return Ok(None);
            }
            let settings = service.db(Settings::load)?;
            if !settings.enabled || settings.revision != req.revision {
                return Err(Failure::Conflict);
            }
            let folders = match req.folders {
                Some(dirs) => dirs,
                None => vec![settings.folder.ok_or(Failure::Invalid)?.id],
            };
            if !unique(&folders)
                || !unique(&req.attachment_ids)
                || folders.len() > 32
                || folders.len() * req.attachment_ids.len() > 1000
            {
                return Err(Failure::Invalid);
            }
            let dirs = folders
                .iter()
                .map(|id| Ok(service.directory(id)?.info))
                .collect::<Result<Vec<_>>>()?;
            Ok(Some((key, settings.independent, dirs, req.attachment_ids)))
        })
        .await?;
    let Some((key, independent, dirs, attachments)) = prepared else {
        return Ok(api_ok(json!({"id":id})));
    };
    let mut items = Vec::with_capacity(attachments.len() * dirs.len());
    if let Some(copy) = backup.clone() {
        if copy.copy_id != email {
            return Err(Failure::Invalid);
        }
        let account = format!("backup:{}", copy.source_id);
        let parts = runtime
            .run_blocking(move |core| Ok(core.prepare_backup_body(copy, false)?.0.attachments))
            .await
            .map_err(|_| Failure::Missing)?;
        for attachment in attachments {
            let part = parts
                .iter()
                .find(|p| format!("backup:{}", p.index) == attachment)
                .ok_or(Failure::Invalid)?;
            for dir in &dirs {
                items.push(Input {
                    account: account.clone(),
                    email: email.clone(),
                    attachment: attachment.clone(),
                    base: part.file_name.clone(),
                    original: Some(part.file_name.clone()),
                    folder: dir.id.clone(),
                    follow,
                    independent,
                    source: None,
                });
            }
        }
    } else {
        // A concurrent read may temporarily withdraw obsolete attachment indexes.
        // Join the core's cache-only rebuild outside the mount's blocking worker.
        let detail = runtime
            .core
            .get_email_async(email.clone())
            .await
            .map_err(|_| Failure::Missing)?;
        let account = detail.summary.account_id;

        for attachment in attachments {
            let part = detail
                .attachments
                .iter()
                .find(|part| part.id == attachment && !part.is_inline)
                .ok_or(Failure::Invalid)?;
            let original = (!part.filename.is_empty()).then(|| part.filename.clone());
            let info = runtime
                .core
                .attachment_info(email.clone(), attachment.clone())
                .await
                .map_err(|_| Failure::Missing)?;
            for dir in &dirs {
                items.push(Input {
                    account: account.clone(),
                    email: email.clone(),
                    attachment: attachment.clone(),
                    base: info.file_name.clone(),
                    original: original.clone(),
                    folder: dir.id.clone(),
                    follow,
                    independent,
                    source: None,
                });
            }
        }
    }
    access
        .run(move |service, session| {
            service.write(session, |db| {
                if replay(db, &id, &key)? {
                    return Ok(());
                }
                if Settings::load(db)?.revision != revision {
                    return Err(Failure::Conflict);
                }
                for dir in dirs {
                    dir.register(db)?;
                }
                enqueue(db, &id, &key, &items, false)?;
                if let Some(copy) = backup {
                    db.execute(
                        "INSERT INTO attachment_export_backups(job,copy_ref) VALUES(?1,?2)",
                        params![
                            id,
                            serde_json::to_string(&copy).map_err(|_| Failure::Invalid)?
                        ],
                    )?;
                }
                Ok(())
            })?;
            service.worker.wake.notify_one();
            runtime.emit_sse("attachment-export", json!({}));
            Ok(json!({"id":id}))
        })
        .await
}

pub(super) fn finish(db: &Connection, id: &str) -> Result<()> {
    db.execute("UPDATE attachment_export_jobs SET finished=unixepoch() WHERE id=?1 AND NOT EXISTS
      (SELECT 1 FROM attachment_export_items WHERE job=?1 AND status IN ('queued','running','waiting','cancelling'))",[id])?;
    Ok(())
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Retry,
    Cancel,
    Hide,
    Restore,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    ids: Vec<String>,
    action: Operation,
}
#[derive(Default, Deserialize)]
#[serde(try_from = "std::collections::BTreeMap<String, Vec<i64>>")]
pub(super) struct Selection {
    item_ids: Option<Vec<i64>>,
}
// Only an empty JSON object addresses the whole job. Derived structs can also
// accept positional arrays, where [] could silently select every position.
impl TryFrom<std::collections::BTreeMap<String, Vec<i64>>> for Selection {
    type Error = &'static str;
    fn try_from(
        mut fields: std::collections::BTreeMap<String, Vec<i64>>,
    ) -> std::result::Result<Self, Self::Error> {
        let item_ids = fields.remove("itemIds");
        if !fields.is_empty() {
            return Err("Unknown selection field");
        }
        Ok(Self { item_ids })
    }
}
impl Selection {
    pub(super) fn scope(&self, db: &Connection, id: &str) -> Result<(Option<String>, usize)> {
        let Some(ids) = &self.item_ids else {
            let total = db.query_row(
                "SELECT count(*) FROM attachment_export_items WHERE job=?",
                [id],
                |r| r.get::<_, u32>(0),
            )?;
            return Ok((None, total as usize));
        };
        if ids.is_empty() || ids.len() > 1000 || ids.iter().any(|v| *v <= 0) {
            return Err(Failure::Invalid);
        }
        let raw = serde_json::to_string(ids).map_err(|_| Failure::Invalid)?;
        let count=db.query_row(
            "SELECT count(*) FROM attachment_export_items WHERE job=? AND id IN (SELECT value FROM json_each(?))",
            params![id,raw], |r|r.get::<_,u32>(0))? as usize;
        if count != ids.len() {
            return Err(Failure::Invalid);
        }
        Ok((Some(raw), count))
    }
}
fn apply(db: &Connection, id: &str, op: Operation, selection: &Selection) -> Result<Value> {
    let (scope, total) = selection.scope(db, id)?;
    let hidden: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM attachment_export_hidden WHERE job=?)",
        [id],
        |r| r.get(0),
    )?;
    let changed = match op {
        Operation::Hide => db.execute(
            "INSERT OR IGNORE INTO attachment_export_hidden(job)
             SELECT id FROM attachment_export_jobs WHERE id=?1 AND finished IS NOT NULL
             AND NOT EXISTS(SELECT 1 FROM attachment_export_items WHERE job=?1
                AND (pending IS NOT NULL OR error IS 'unverified' OR status IN ('queued','running','waiting','cancelling')))",
            [id],
        )?,
        Operation::Restore => db.execute("DELETE FROM attachment_export_hidden WHERE job=?", [id])?,
        _ if hidden => 0,
        Operation::Retry | Operation::Cancel => {
            let change = if op == Operation::Retry {
                "SET status=CASE WHEN json_extract(pending,'$.cancel')=1 THEN 'cancelling' ELSE 'queued' END,
                    error=NULL,wake=0 WHERE status='failed'".to_owned()
            } else {
                format!("SET status=CASE WHEN pending IS NULL THEN 'cancelled' ELSE 'cancelling' END,
                    wake=0, error=NULL WHERE {}", history::CANCEL)
            };
            let sql = format!("UPDATE attachment_export_items {change} AND job=?1
                AND (?2 IS NULL OR id IN (SELECT value FROM json_each(?2)))");
            let count = db.execute(&sql, params![id, scope])?;
            if count > 0 {
                if op == Operation::Retry {
                    db.execute("UPDATE attachment_export_jobs SET finished=NULL WHERE id=?", [id])?;
                    wake_job(db,id)?;
                } else {
                    finish(db, id)?;
                }
            }
            count
        }
    };
    let eligible = if matches!(op, Operation::Hide | Operation::Restore) {
        1
    } else {
        total
    };
    Ok(json!({"id":id,"changed":changed,"skipped":eligible-changed}))
}
// A disabled export or a selection with no failed items needs no mount access.
// Check again in the write transaction after a potentially slow directory open.
fn skipped_retry(
    db: &Connection,
    ids: &[String],
    selection: &Selection,
) -> Result<Option<Vec<Value>>> {
    if !Settings::load(db)?.enabled {
        return Err(Failure::Conflict);
    }
    let mut skipped = Vec::with_capacity(ids.len());
    for id in ids {
        let (scope, total) = selection.scope(db, id)?;
        let eligible = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM attachment_export_items WHERE job=?1 AND status='failed'
               AND NOT EXISTS(SELECT 1 FROM attachment_export_hidden WHERE job=?1)
               AND (?2 IS NULL OR id IN (SELECT value FROM json_each(?2))))",
            params![id, scope],
            |r| r.get::<_, bool>(0),
        )?;
        if eligible {
            return Ok(None);
        }
        skipped.push(json!({"id":id,"changed":0,"skipped":total}));
    }
    Ok(Some(skipped))
}
async fn change(
    access: Access,
    batch: Batch,
    selection: Selection,
    single: bool,
) -> Result<Response> {
    if batch.ids.len() > 20 || !unique(&batch.ids) {
        return Err(Failure::Invalid);
    }
    let runtime = access.state.ready_runtime();
    let retry = batch.action == Operation::Retry;
    let op = move |service: &Service, session: &ValidatedSession| {
        let response = |mut results: Vec<Value>| {
            if single {
                results.remove(0)
            } else {
                Value::Array(results)
            }
        };
        let mount = if retry {
            if let Some(skipped) =
                service.write(session, |db| skipped_retry(db, &batch.ids, &selection))?
            {
                return Ok(response(skipped));
            }
            service.root().map(drop)
        } else {
            Ok(())
        };
        let _permit = (batch.action != Operation::Cancel)
            .then(|| service.worker.cleanup.try_read().map_err(|_| Failure::Busy))
            .transpose()?;
        let results = service.write(session, |db| {
            if let Err(error) = mount {
                return skipped_retry(db, &batch.ids, &selection)?.ok_or(error);
            }
            if retry && !Settings::load(db)?.enabled {
                return Err(Failure::Conflict);
            }
            batch
                .ids
                .iter()
                .map(|id| apply(db, id, batch.action, &selection))
                .collect::<Result<Vec<_>>>()
        })?;
        if batch.action == Operation::Cancel {
            service.worker.interrupt();
        } else if retry {
            service.worker.wake.notify_one();
        }
        if let Some(runtime) = runtime {
            runtime.emit_sse("attachment-export", json!({}));
        }
        Ok(response(results))
    };
    if retry {
        access.on_mount(op).await
    } else {
        access.run(op).await
    }
}
pub(super) async fn batch(
    Extension(access): Extension<Access>,
    Json(batch): Json<Batch>,
) -> Result<Response> {
    change(access, batch, Selection::default(), false).await
}
pub(super) async fn cancel(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> Result<Response> {
    change(
        access,
        Batch {
            ids: vec![id],
            action: Operation::Cancel,
        },
        selection,
        true,
    )
    .await
}
pub(super) async fn retry(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> Result<Response> {
    change(
        access,
        Batch {
            ids: vec![id],
            action: Operation::Retry,
        },
        selection,
        true,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_operations_hide_restore_expiry_and_replay() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("schema.sql"))?;
        let id = Uuid::new_v4().to_string();
        let input = Input {
            account: "m".into(),
            email: "e".into(),
            attachment: "x".into(),
            base: "invoice".into(),
            original: None,
            folder: "a".into(),
            follow: true,
            independent: true,
            source: None,
        };
        enqueue(&db, &id, "key", &vec![input.clone(); 5], false)?;
        enqueue(&db, "other", "key", std::slice::from_ref(&input), false)?;
        db.execute(
            "UPDATE attachment_export_items SET status='done' WHERE id=1",
            [],
        )?;
        db.execute(
            "UPDATE attachment_export_items SET status='failed',error='full' WHERE id IN (2,3)",
            [],
        )?;
        db.execute("UPDATE attachment_export_items SET status='failed',error='unverified',pending='{}' WHERE id=4",[])?;
        let all = Selection::default();
        let selected = |ids| Selection {
            item_ids: Some(ids),
        };
        for ids in [vec![], vec![2, 2], vec![2, 6], vec![-1], vec![7]] {
            assert_eq!(
                apply(&db, &id, Operation::Retry, &selected(ids)),
                Err(Failure::Invalid)
            );
        }
        for invalid in [
            json!([]),
            json!([[]]),
            json!(null),
            json!({"itemIds":null}),
            json!({"other":[]}),
        ] {
            assert!(serde_json::from_value::<Selection>(invalid).is_err());
        }
        assert!(
            serde_json::from_value::<Selection>(json!({}))
                .unwrap()
                .item_ids
                .is_none()
        );
        assert_eq!(apply(&db, &id, Operation::Hide, &all)?["changed"], 0);
        assert_eq!(
            apply(&db, &id, Operation::Retry, &selected(vec![1, 2]))?["skipped"],
            1
        );
        assert_eq!(
            apply(&db, &id, Operation::Cancel, &selected(vec![2]))?["changed"],
            1
        );
        assert_eq!(apply(&db, &id, Operation::Cancel, &all)?["changed"], 1);
        assert_eq!(apply(&db, &id, Operation::Hide, &all)?["changed"], 0);
        db.execute(
            "UPDATE attachment_export_items SET status='done',pending=NULL,error=NULL WHERE id=4",
            [],
        )?;
        assert_eq!(apply(&db, &id, Operation::Hide, &all)?["changed"], 1);
        assert!(replay(&db, &id, "key")?);
        assert_eq!(apply(&db, &id, Operation::Retry, &all)?["changed"], 0);
        assert_eq!(apply(&db, &id, Operation::Restore, &all)?["changed"], 1);
        assert_eq!(apply(&db, &id, Operation::Hide, &all)?["changed"], 1);
        db.execute(
            "UPDATE attachment_export_jobs SET finished=1 WHERE id=?",
            [&id],
        )?;
        enqueue(&db, "next", "key", &[input], false)?;
        assert!(!replay(&db, &id, "key")?);
        assert_eq!(
            db.query_row("SELECT count(*) FROM attachment_export_hidden", [], |r| r
                .get::<_, i64>(
                0
            ))?,
            0
        );
        Ok(())
    }
}
