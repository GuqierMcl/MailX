//! Changing the default and enqueuing verified sources is atomic. Cleanup is separate.
use super::{
    jobs::{Input, enqueue, fingerprint, replay},
    locations::{JOINS, Location, SELECT},
    removal::Remove,
    settings::Settings,
    *,
};
use axum::extract::Path;

use serde_json::Value;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Destination {
    revision: i64,
    folder: String,
    independent: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Apply {
    request_id: String,
    destination: Destination,
    token: String,
}
struct Plan {
    old: String,
    next: Settings,
    items: Vec<Input>,
    summary: Value,
    token: String,
}
fn require_idle(db: &Connection, folder: &str) -> Result<()> {
    let sql = "SELECT EXISTS(SELECT 1 FROM attachment_export_items WHERE folder=?
               AND follow_default=1 AND status IN ('queued','running','waiting','cancelling'))";
    if db.query_row(sql, [folder], |r| r.get::<_, bool>(0))? {
        return Err(Failure::Busy);
    }
    Ok(())
}

impl Service {
    fn plan(&self, destination: &Destination) -> Result<Plan> {
        let mut next = self.db(Settings::load)?;
        if next.revision != destination.revision || !next.enabled {
            return Err(Failure::Conflict);
        }
        let old = next.folder.take().ok_or(Failure::Invalid)?;
        if destination.folder.is_empty() || old.id == destination.folder {
            return Err(Failure::Invalid);
        }
        let target = self.directory(&destination.folder)?;
        let links = target.probe()?;
        next.folder = Some(target.info);
        next.independent = destination.independent;
        let rows = self.db(|db| {
            require_idle(db,&old.id)?;
            let sql=format!("{SELECT}{JOINS} WHERE l.folder=? AND l.follow_default=1 AND l.removed IS NULL AND l.removing IS NULL ORDER BY l.id");
            let mut stmt=db.prepare(&sql)?;
            let rows=stmt.query_map([&old.id],Location::row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut items = vec![];
        let mut bytes = 0u64;
        let mut skipped = vec![];
        for l in rows {
            self.worker.check_stop()?;
            if let Err(problem) = self.check(&l) {
                skipped.push(json!({"name":l.name,"problem":problem}));
                continue;
            }
            bytes = bytes.saturating_add(l.stamp.size);
            items.push(Input {
                source: Some(l.id),
                folder: destination.folder.clone(),
                independent: l.input.independent || destination.independent,
                ..l.input
            });
        }
        let ids = items.iter().map(|i| i.source).collect::<Vec<_>>();
        let token = fingerprint(&(destination, &old, &ids, &skipped))?;
        let summary = json!({"from":old,"to":next.folder,"count":items.len(),"bytes":bytes,"skipped":skipped,"token":token,"links":links});
        Ok(Plan {
            old: old.id,
            next,
            items,
            summary,
            token,
        })
    }
}
pub(super) async fn preview(
    Extension(access): Extension<Access>,
    Json(req): Json<Destination>,
) -> Result<Response> {
    access
        .on_mount(move |service, _| Ok(service.plan(&req)?.summary))
        .await
}
pub(super) async fn apply(
    Extension(access): Extension<Access>,
    Json(req): Json<Apply>,
) -> Result<Response> {
    let runtime = access.state.ready_runtime();
    let guard = access
        .state
        .exports
        .worker
        .exclusive
        .clone()
        .try_lock_owned()
        .map_err(|_| Failure::Busy)?;
    access
        .run(move |service, session| {
            let _guard = guard;
            let key = fingerprint(&req)?;
            let id = &req.request_id;
            if service.db(|db| replay(db, id, &key))? {
                return Ok(json!({"id":id}));
            }
            let plan = service.plan(&req.destination)?;
            if plan.token != req.token {
                return Err(Failure::Changed);
            }
            service.write(session, |db| {
                // Recheck inside the revision update: another browser may have submitted
                // a default job while the filesystem was being verified.
                require_idle(db, &plan.old)?;
                plan.next.save(db)?;
                enqueue(db, id, &key, &plan.items, true)
            })?;
            service.worker.wake.notify_one();
            if let Some(runtime) = runtime {
                runtime.emit_sse("attachment-export", json!({"settings":true}));
            }
            Ok(json!({"id":id}))
        })
        .await
}
pub(super) async fn cleanup(
    Extension(access): Extension<Access>,
    Path(job): Path<String>,
    Json(req): Json<Remove>,
) -> Result<Response> {
    removal::remove(access, req, Some(job)).await
}

// Never derive the deletion scope from a visible page of task details.
pub(super) async fn candidates(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> Result<Response> {
    access
        .run(move |service, _| service.db(|db| cleanup_candidates(db, &id)))
        .await
}
#[derive(Serialize)]
pub(super) struct Candidate {
    pub id: i64,
    label: String,
    #[serde(skip)]
    pub target: i64,
}

pub(super) fn cleanup_candidates(db: &Connection, id: &str) -> Result<Vec<Candidate>> {
    let sql = "SELECT DISTINCT old.id,d.path,old.name,new.id FROM attachment_export_items i
        JOIN attachment_export_jobs j ON i.job=j.id AND j.migration=1 AND j.finished IS NOT NULL
        JOIN attachment_export_locations old ON old.id=i.source AND old.removed IS NULL AND old.follow_default=1
        JOIN attachment_export_locations new ON new.id=i.location AND new.removed IS NULL AND old.id<>new.id
        JOIN attachment_export_directories d ON d.id=old.folder
        WHERE i.job=? AND i.status='done' AND new.file=old.file
        AND new.removing IS NULL AND old.removing IS NULL
        AND NOT EXISTS(SELECT 1 FROM attachment_export_hidden h WHERE h.job=i.job)
        AND old.folder IS NOT (SELECT folder FROM attachment_export_settings)
        ORDER BY old.id";
    let mut stmt = db.prepare(sql)?;
    let rows = stmt.query_map([id], |r| {
        let label = format!("{}/{}", r.get::<_, String>(1)?, r.get::<_, String>(2)?);
        Ok(Candidate {
            id: r.get(0)?,
            label,
            target: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
#[test]
fn cleanup_uses_the_entire_migration_and_excludes_removed_destinations() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("schema.sql"))?;
    db.execute_batch(
        "INSERT INTO attachment_export_directories VALUES ('a','Archive'), ('b','New');
        INSERT INTO attachment_export_jobs VALUES ('job','key',1,1,2);
        UPDATE attachment_export_settings SET folder='b';",
    )?;
    for n in 1..=64 {
        db.execute(
            "INSERT INTO attachment_export_files(id,account,email,attachment,base,digest,size) VALUES (?1,'m','e',?1,?1,'sum',1)",
            [n],
        )?;
        db.execute("INSERT INTO attachment_export_locations(id,file,folder,name,identity,kind,follow_default,independent,created,parent)
            VALUES (?1,?1,'a',?1,'a','copy',1,1,1,'disk:1'),(100+?1,?1,'b',?1,'b','copy',1,1,1,'disk:2')",[n])?;
        db.execute("INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status,source,location)
            VALUES('job','m','e',?1,?1,'b',1,1,'done',?1,100+?1)",[n])?;
    }
    let all = cleanup_candidates(&db, "job")?;
    assert_eq!(all.len(), 64);
    assert_eq!(all[63].label, "Archive/64");
    db.execute(
        "UPDATE attachment_export_locations SET removed=2 WHERE id=164",
        [],
    )?;
    assert_eq!(cleanup_candidates(&db, "job")?.len(), 63);
    db.execute("UPDATE attachment_export_settings SET folder='a'", [])?;
    assert!(cleanup_candidates(&db, "job")?.is_empty());
    Ok(())
}
