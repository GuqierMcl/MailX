//! Only recorded locations can be inspected or removed. No request contains a file path.
use super::{
    locations::{JOINS, Location, SELECT},
    *,
};

use axum::extract::Query;
use rusqlite::{ToSql, params_from_iter};
use std::os::unix::fs::MetadataExt;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Filter {
    offset: u32,
    account: String,
    folder: String,
    folder_id: String,
    location_id: Option<i64>,
    name: String,
    since: i64,
    until: Option<i64>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: i64,
    folder: String,
    path: String,
    name: String,
    kind: String,
    created: i64,
    size: u64,
    account: String,
    problem: Option<Failure>,
    checked: bool,
    shared: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery: Option<removal::Recovery>,
}
impl Filter {
    fn statement(&self) -> (String, Vec<&dyn ToSql>) {
        // Drive the page from live locations in id order even when the
        // account filter would otherwise start at files and sort all matches.
        let index = if self.location_id.is_none() && self.folder_id.is_empty() {
            " INDEXED BY export_locations_live CROSS"
        } else {
            ""
        };
        let mut sql = format!("{SELECT}{index}{JOINS} WHERE l.removed IS NULL AND l.created>=?");
        let mut args: Vec<&dyn ToSql> = vec![&self.since];
        if let Some(until) = &self.until {
            sql.push_str(" AND l.created<?");
            args.push(until);
        }
        if !self.folder_id.is_empty() {
            sql.push_str(" AND l.folder=?");
            args.push(&self.folder_id);
        }
        if let Some(id) = &self.location_id {
            sql.push_str(" AND l.id=?");
            args.push(id);
        }
        if !self.account.is_empty() {
            sql.push_str(" AND f.account=?");
            args.push(&self.account);
        }
        if !self.folder.is_empty() {
            sql.push_str(" AND instr(d.path,?)>0");
            args.push(&self.folder);
        }
        if !self.name.is_empty() {
            sql.push_str(" AND instr(lower(l.name),lower(?))>0");
            args.push(&self.name);
        }
        sql.push_str(" ORDER BY l.id DESC LIMIT 21 OFFSET ?");
        args.push(&self.offset);
        (sql, args)
    }
    fn query(&self, db: &Connection) -> Result<Vec<(Location, Entry)>> {
        let (sql, args) = self.statement();
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args), |r| {
            let l = Location::row(r)?;
            let entry = Entry {
                id: l.id,
                folder: l.input.folder.clone(),
                path: r.get(13)?,
                name: l.name.clone(),
                kind: r.get(6)?,
                created: r.get(14)?,
                size: l.stamp.size,
                account: l.input.account.clone(),
                problem: None,
                checked: false,
                shared: None,
                recovery: None,
            };
            Ok((l, entry))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
pub(super) fn accounts(state: &AppState) -> serde_json::Value {
    let items = state
                .ready_runtime()
                .and_then(|runtime| runtime.core.accounts_list().ok())
                .unwrap_or_default()
                .into_iter()
                .map(|a| json!({
                    "id": a.id,
                    "name": a.email_address,
                    "local": matches!(a.authentication, mailx_core::AccountAuthenticationSummary::Local),
                }))
                .collect::<Vec<_>>();

    serde_json::Value::Array(items)
}
pub(super) async fn list(
    State(state): State<Arc<AppState>>,
    Extension(access): Extension<Access>,
    Query(filter): Query<Filter>,
) -> Result<Response> {
    access
        .run(move |service, _| {
            let records = service.db(|db| filter.query(db))?;
            let more = records.len() > 20;
            let items = records
                .into_iter()
                .take(20)
                .map(|(_, entry)| entry)
                .collect::<Vec<_>>();
            Ok(json!({"items":items,"hasMore":more,"accounts":accounts(&state)}))
        })
        .await
}
impl Entry {
    fn inspect(mut self, service: &Service, location: &Location) -> Self {
        self.checked = true;
        self.shared = Some(false);
        if location.removing.is_some() {
            match service.recovery(location) {
                Ok(status) => self.recovery = Some(status),
                Err(e) => {
                    self.recovery = Some(removal::Recovery::Blocked);
                    self.problem = Some(e);
                }
            }
        } else {
            self.problem = service
                .recorded_directory(location)
                .and_then(|dir| {
                    let file = dir.verify(&location.name, &location.stamp)?;
                    self.shared = Some(file.metadata()?.nlink() > 1);
                    Ok(())
                })
                .err();
        }
        self
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Verify {
    id: i64,
}
pub(super) async fn verify(
    Extension(access): Extension<Access>,
    Json(req): Json<Verify>,
) -> Result<Response> {
    // Keep the permit in the blocking closure. Dropping a browser request cannot
    // interrupt a filesystem read that the kernel has already started.
    let permit = access
        .state
        .exports
        .verifications
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Failure::Busy)?;
    access
        .run(move |service, _| {
            let _permit = permit;
            let filter = Filter {
                location_id: Some(req.id),
                ..Default::default()
            };
            let (location, entry) = service
                .db(|db| filter.query(db))?
                .pop()
                .ok_or(Failure::Missing)?;
            Ok(entry.inspect(service, &location))
        })
        .await
}
impl Service {
    pub(super) fn recorded_directory(&self, l: &Location) -> Result<directory::OpenDir> {
        if l.removing.is_none() {
            self.db(|db| l.require_settled(db))?;
        }
        let dir = self.directory(&l.input.folder)?;
        if dir.identity()? != l.parent {
            return Err(Failure::Changed);
        }
        Ok(dir)
    }
    pub(super) fn check(&self, l: &Location) -> Result<()> {
        self.recorded_directory(l)?.verify(&l.name, &l.stamp)?;
        Ok(())
    }
}

#[test]
fn exact_filters_use_indexes_on_large_history() -> Result<()> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    db.execute_batch("INSERT INTO attachment_export_directories VALUES('a','A'),('b','B');
        INSERT INTO attachment_export_files(id,account,email,attachment,base,digest,size) VALUES(1,'m','e','p','x','d',1);
        WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<100000)
        INSERT INTO attachment_export_locations(file,folder,name,identity,kind,follow_default,independent,created,parent)
        SELECT 1,CASE WHEN x<=3 THEN 'a' ELSE 'b' END,'file-'||x,'i','copy',1,0,10,'disk:1' FROM n;")?;
    let exact = Filter {
        location_id: Some(2),
        ..Default::default()
    };
    let folder = Filter {
        folder_id: "a".into(),
        ..Default::default()
    };
    for (filter, index, count) in [
        (Filter::default(), "export_locations_live", 21),
        (
            Filter {
                account: "m".into(),
                ..Default::default()
            },
            "export_locations_live",
            21,
        ),
        (exact, "INTEGER PRIMARY KEY", 1),
        (folder, "export_locations_folder", 3),
    ] {
        let (sql, args) = filter.statement();
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let plan = stmt
            .query_map(params_from_iter(args), |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(" ");
        assert!(
            plan.contains(index) && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
        if filter.location_id.is_some() || !filter.folder_id.is_empty() {
            assert!(!plan.contains("SCAN l"), "{plan}");
        }
        assert_eq!(filter.query(&db)?.len(), count);
    }
    let combined = Filter {
        location_id: Some(2),
        folder_id: "b".into(),
        name: "file-2".into(),
        account: "m".into(),
        until: Some(11),
        ..Default::default()
    };
    assert!(combined.query(&db)?.is_empty());
    Ok(())
}
