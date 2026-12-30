use super::*;
use axum::extract::Query;
use rusqlite::params;
use serde_json::Value;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub revision: i64,
    pub enabled: bool,
    pub folder: Option<Directory>,
    pub independent: bool,
}
impl Settings {
    pub fn load(db: &Connection) -> Result<Self> {
        let sql = "SELECT revision,enabled,folder,independent,path
                   FROM attachment_export_settings s
                   LEFT JOIN attachment_export_directories d ON d.id=s.folder WHERE s.id=1";
        Ok(db.query_row(sql, [], |r| {
            let id: Option<String> = r.get(2)?;
            Ok(Self {
                revision: r.get(0)?,
                enabled: r.get(1)?,
                folder: match id {
                    Some(id) => Some(Directory {
                        id,
                        path: r.get(4)?,
                    }),
                    None => None,
                },
                independent: r.get(3)?,
            })
        })?)
    }
    pub fn save(&self, db: &Connection) -> Result<()> {
        if let Some(folder) = &self.folder {
            folder.register(db)?;
        }
        let sql = "UPDATE attachment_export_settings
                   SET revision=revision+1,enabled=?1,folder=?2,independent=?3
                   WHERE id=1 AND revision=?4";
        let folder = self.folder.as_ref().map(|f| &f.id);
        if db.execute(
            sql,
            params![self.enabled, folder, self.independent, self.revision],
        )? != 1
        {
            return Err(Failure::Conflict);
        }
        Ok(())
    }
}
fn snapshot(service: &Service) -> Result<Value> {
    let settings = service.db(Settings::load)?;
    let root = service.root().map(|_| ());
    let problem = root
        .and_then(|_| match &settings.folder {
            Some(d) => service.directory(&d.id).map(|_| ()),
            None => Ok(()),
        })
        .err();
    Ok(json!({"settings":settings,"mounted":root.is_ok(),"problem":problem}))
}
pub(super) async fn get(Extension(access): Extension<Access>) -> Result<Response> {
    access.on_mount(|service, _| snapshot(service)).await
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Update {
    revision: i64,
    enabled: bool,
    folder: Option<String>,
    independent: bool,
}
pub(super) async fn update(
    Extension(access): Extension<Access>,
    Json(req): Json<Update>,
) -> Result<Response> {
    let runtime = access.state.ready_runtime();
    access
        .on_mount(move |service, session| {
            let mut settings = service.db(Settings::load)?;
            if settings.revision != req.revision {
                return Err(Failure::Conflict);
            }
            if req.enabled {
                let dir = service.directory(
                    req.folder
                        .filter(|s| !s.is_empty())
                        .as_deref()
                        .ok_or(Failure::Invalid)?,
                )?;
                dir.probe()?;
                settings.folder = Some(dir.info);
            }
            settings.enabled = req.enabled;
            settings.independent = req.independent;
            let _permit = service
                .worker
                .cleanup
                .try_read()
                .map_err(|_| Failure::Busy)?;
            service.write(session, |db| settings.save(db))?;
            drop(_permit);
            if let Some(runtime) = runtime {
                runtime.emit_sse("attachment-export", json!({"settings":true}));
            }
            snapshot(service)
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Parent {
    #[serde(default)]
    id: String,
}
impl Directory {
    pub(super) fn register(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT OR IGNORE INTO attachment_export_directories (id,path) VALUES (?1,?2)",
            params![self.id, self.path],
        )?;
        Ok(())
    }
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Browse {
    id: String,
    name: String,
    offset: u32,
}
pub(super) async fn browse(
    Extension(access): Extension<Access>,
    Query(parent): Query<Browse>,
) -> Result<Response> {
    access
        .on_mount(move |service, _| {
            let (dir, trail) = service.resolve(&parent.id)?;
            let mut items = dir.children(&parent.name, parent.offset as usize)?;
            let more = items.len() > 20;
            items.truncate(20);
            // GET only caches bounded lookup hints. Reopen the full chain on
            // every use and only persist a selection in a CSRF-checked write.
            let mut browsed = service.browsed.lock().map_err(|_| Failure::Storage)?;
            for item in trail.iter().chain(&items) {
                if browsed.len() == 4096 {
                    browsed.pop_front();
                }
                browsed.push_back(item.clone());
            }
            drop(browsed);
            Ok(json!({"items":items,"trail":trail,"hasMore":more}))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    parent: String,
    name: String,
}
pub(super) async fn create(
    Extension(access): Extension<Access>,
    Json(req): Json<Create>,
) -> Result<Response> {
    access
        .on_mount(move |service, session| {
            let _guard = service
                .worker
                .exclusive
                .try_lock()
                .map_err(|_| Failure::Busy)?;
            let dir = service.directory(&req.parent)?;
            let parent = dir.identity()?;
            service.write(session, |db| {
                if locations::Location::reserved(db, &parent, &req.name, None)? {
                    return Err(Failure::Conflict);
                }
                Ok(())
            })?;
            let child = dir.create(&req.name)?;
            service.write(session, |db| child.register(db))?;
            Ok(child)
        })
        .await
}
pub(super) async fn probe(
    Extension(access): Extension<Access>,
    Json(req): Json<Parent>,
) -> Result<Response> {
    access
        .on_mount(move |service, session| {
            let links = service.directory(&req.id)?.probe()?;
            service.write(session, |db| {
                db.execute(
                    "DELETE FROM attachment_export_pauses WHERE folder IN ('',?)",
                    [&req.id],
                )?;
                Ok(())
            })?;
            service.worker.wake.notify_one();
            Ok(json!({"hardLinks":links}))
        })
        .await
}

pub(super) async fn favorites(Extension(access): Extension<Access>) -> Result<Response> {
    access
        .on_mount(|service, _| {
            let dirs = service.db(|db| {
                let mut stmt = db.prepare(
                    "SELECT d.id,d.path FROM attachment_export_favorites f
                JOIN attachment_export_directories d ON f.folder=d.id ORDER BY f.rowid DESC",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok(Directory {
                        id: r.get(0)?,
                        path: r.get(1)?,
                    })
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            Ok(dirs
                .into_iter()
                .map(|d| {
                    let problem = service.directory(&d.id).err();
                    json!({"id":d.id,"path":d.path,"problem":problem})
                })
                .collect::<Vec<_>>())
        })
        .await
}

pub(super) async fn favorite(
    Extension(access): Extension<Access>,
    axum::extract::Path(id): axum::extract::Path<String>,
    method: http::Method,
) -> Result<Response> {
    let runtime = access.state.ready_runtime();
    access
        .on_mount(move |service, session| {
            let folder = (method == http::Method::PUT)
                .then(|| service.directory(&id))
                .transpose()?;
            let sql = if folder.is_some() {
                "INSERT OR IGNORE INTO attachment_export_favorites(folder) VALUES (?)"
            } else {
                // An unavailable directory can still be removed from favorites.
                "DELETE FROM attachment_export_favorites WHERE folder=?"
            };
            service.write(session, |db| {
                if let Some(dir) = folder {
                    dir.info.register(db)?;
                }
                db.execute(sql, [id])?;
                Ok(())
            })?;
            if let Some(runtime) = runtime {
                runtime.emit_sse("attachment-export", json!({"settings":true}));
            }
            Ok(json!({}))
        })
        .await
}
