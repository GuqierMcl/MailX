//! Recent task history reads only the instance database. Filter the jobs first,
//! then aggregate every position of each matching job, including nonmatching ones.
use super::*;
use axum::extract::{Path, Query};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

const COUNTS: &str = "SELECT
        (SELECT count(*) FROM attachment_export_jobs WHERE finished IS NULL),
        (SELECT count(DISTINCT job) FROM attachment_export_items i INDEXED BY export_items_attention
          WHERE status IN ('waiting','failed') AND NOT EXISTS
             (SELECT 1 FROM attachment_export_hidden h WHERE h.job=i.job)),
        (SELECT id FROM attachment_export_jobs ORDER BY created DESC,rowid DESC LIMIT 1)";
fn counts(db: &Connection) -> Result<Value> {
    Ok(db.query_row(COUNTS, [], |r| {
        Ok(json!({"active": r.get::<_, u32>(0)?,
        "attention": r.get::<_, u32>(1)?, "latest": r.get::<_, Option<String>>(2)?}))
    })?)
}
pub(super) async fn summary(Extension(access): Extension<Access>) -> Result<Response> {
    access.run(|service, _| service.db(counts)).await
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Filter {
    cursor: String,
    group: String,
    status: String,
    account: String,
    folder_id: String,
    folder: String,
    name: String,
    since: i64,
    until: Option<i64>,
    migration: Option<bool>,
    hidden: bool,
}

// Use the same predicate for the preview and the write, including publication races.
pub(super) const CANCEL: &str = "status IN ('queued','waiting','running') AND
    (pending IS NULL OR json_type(pending,'$.writing') IS 'text')";
const CHECK: &str = "(error IS 'unverified' OR (status='failed' AND pending IS NOT NULL)
    OR (status='waiting' AND json_type(pending,'$.temp') IS 'text'))";
const STATES: [&str; 8] = [
    "queued",
    "running",
    "waiting",
    "done",
    "failed",
    "cancelled",
    "cancelling",
    "shelved",
];
fn predicate(state: &str) -> Result<&'static str> {
    match state {
        "" => Ok("1"),
        "unverified" => Ok(CHECK),
        "attention" => Ok("status IN ('waiting','failed')"),
        "active" => Ok("status IN ('queued','running','waiting','cancelling')"),
        s if STATES.contains(&s) => Ok("status=:state"),
        _ => Err(Failure::Invalid),
    }
}
fn job(db: &Connection, id: &str) -> Result<Value> {
    let sql = format!("SELECT j.created,j.migration,count(*),sum(i.status='done'),sum(i.status='failed'),
        sum(i.status='cancelled'),sum(i.status='waiting'),sum(i.kind IS 'fallback'),sum(i.status='running'),
        sum({CHECK}),sum({CANCEL}),count(DISTINCT json_array(i.account,i.email,i.attachment)),
        count(DISTINCT i.folder),min(i.error),
        (SELECT base FROM attachment_export_items WHERE job=?1 ORDER BY id LIMIT 1),
        (SELECT y.path FROM attachment_export_items x JOIN attachment_export_directories y ON y.id=x.folder WHERE x.job=?1 ORDER BY x.id LIMIT 1),
        h.job IS NOT NULL,max(i.pending IS NOT NULL),sum(i.status='cancelling'),sum(i.status='shelved')
        FROM attachment_export_items i JOIN attachment_export_jobs j ON j.id=i.job
        LEFT JOIN attachment_export_hidden h ON h.job=i.job WHERE i.job=?1 GROUP BY i.job");
    let mut stmt = db.prepare_cached(&sql)?;
    stmt.query_row([id], |r| Ok(json!({
        "id":id, "created": r.get::<_, i64>(0)?, "migration": r.get::<_, bool>(1)?, "total": r.get::<_, u32>(2)?,
        "done": r.get::<_, u32>(3)?, "failed": r.get::<_, u32>(4)?, "cancelled": r.get::<_, u32>(5)?,
        "waiting": r.get::<_, u32>(6)?, "fallback": r.get::<_, u32>(7)?, "running": r.get::<_, u32>(8)?,
        "unverified": r.get::<_, u32>(9)?, "cancellable": r.get::<_, u32>(10)?, "attachments": r.get::<_, u32>(11)?,
        "folders": r.get::<_, u32>(12)?, "error": r.get::<_, Option<String>>(13)?, "name": r.get::<_, String>(14)?,
        "path": r.get::<_, String>(15)?, "hidden": r.get::<_, bool>(16)?, "pending": r.get::<_, bool>(17)?,
        "cancelling": r.get::<_, u32>(18)?, "shelved": r.get::<_, u32>(19)?
    }))).optional()?.ok_or(Failure::Missing)
}
impl Filter {
    fn page(&self, db: &Connection) -> Result<Value> {
        let (time, row) = if self.cursor.is_empty() {
            (i64::MAX, i64::MAX)
        } else {
            let (t, r) = self.cursor.split_once(':').ok_or(Failure::Invalid)?;
            (
                t.parse().map_err(|_| Failure::Invalid)?,
                r.parse().map_err(|_| Failure::Invalid)?,
            )
        };
        let group = match self.group.as_str() {
            "" | "attention" | "shelved" => "1",
            "active" => "j.finished IS NULL",
            "finished" => "j.finished IS NOT NULL",
            _ => return Err(Failure::Invalid),
        };
        let state = predicate(&self.status)?.replace(":state", "?8");
        let period = "j.created>=?1 AND j.created<?2 AND (?3 IS NULL OR j.migration=?3)";
        let position = format!(
            "(?4='' OR i.account=?4) AND (?5='' OR i.folder=?5)
            AND instr(lower(d.path),lower(?6))>0
            AND (?7='' OR instr(lower(i.base),lower(?7))>0 OR instr(lower(i.original),lower(?7))>0
                OR instr(lower(coalesce(i.name,json_extract(i.pending,'$.name'))),lower(?7))>0)
            AND (?8='' OR {state})"
        );
        let scope = params![
            self.since,
            self.until.unwrap_or(i64::MAX),
            self.migration,
            self.account,
            self.folder_id,
            self.folder,
            self.name,
            self.status
        ];
        // Count what switching to Needs attention would show, independent of the current
        // group and cursor. A failure in a different folder must not qualify this position.
        let needs_attention = predicate("attention")?;
        // Keep the partial index first. Starting at the date range visits every finished job.
        let count_sql = format!(
            "SELECT count(DISTINCT i.job) FROM attachment_export_items i INDEXED BY export_items_attention
            CROSS JOIN attachment_export_jobs j ON j.id=i.job
            CROSS JOIN attachment_export_directories d ON d.id=i.folder
            WHERE {needs_attention} AND {period} AND {position}
            AND NOT EXISTS(SELECT 1 FROM attachment_export_hidden h WHERE h.job=i.job)"
        );
        let attention: u32 = db.query_row(&count_sql, scope, |r| r.get(0))?;
        let required = match self.group.as_str() {
            "attention" => needs_attention,
            "shelved" => "i.status='shelved'",
            _ => "1",
        };
        let sql = format!("SELECT j.id,j.created,j.rowid FROM attachment_export_jobs j
            WHERE (j.created,j.rowid)<(?9,?10) AND {period} AND {group}
            AND EXISTS(SELECT 1 FROM attachment_export_hidden h WHERE h.job=j.id)=?11
            AND EXISTS(SELECT 1 FROM attachment_export_items i JOIN attachment_export_directories d ON d.id=i.folder
                WHERE i.job=j.id AND {required} AND {position})
            ORDER BY j.created DESC,j.rowid DESC LIMIT 21");
        let mut stmt = db.prepare(&sql)?;
        let page = params![time, row, self.hidden];
        let args = rusqlite::params_from_iter(scope.iter().chain(page));
        let rows = stmt.query_map(args, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut items = vec![];
        let mut cursor = None;
        let mut more = false;
        for row in rows {
            let (id, time, seq) = row?;
            if items.len() == 20 {
                more = true;
                break;
            }
            cursor = Some(format!("{time}:{seq}"));
            items.push(job(db, &id)?);
        }
        Ok(
            json!({"items":items,"attention":attention,"hasMore":more,"next":cursor.filter(|_|more)}),
        )
    }
}
pub(super) async fn list(
    Extension(access): Extension<Access>,
    Query(filter): Query<Filter>,
) -> Result<Response> {
    let state = access.state.clone();
    access
        .run(move |service, _| {
            let mut page = service.db(|db| filter.page(db))?;
            page["accounts"] = files::accounts(&state);
            Ok(page)
        })
        .await
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Positions {
    after: i64,
    status: String,
}
impl Positions {
    fn page(&self, db: &Connection, id: &str) -> Result<Value> {
        let summary = job(db, id)?;
        let eligible = shelving::ELIGIBLE;
        let state = predicate(&self.status)?.replace(":state", "?3");
        let sql = format!("SELECT i.id,coalesce(i.name,json_extract(i.pending,'$.name'),i.base),d.path,i.status,i.kind,i.error,l.id,
            old.id,origin.path,old.name,i.base,json_array(i.account,i.email,i.attachment),{CANCEL},{CHECK},i.folder,{eligible},coalesce(i.original,i.base)
            FROM attachment_export_items i JOIN attachment_export_directories d ON i.folder=d.id
            LEFT JOIN attachment_export_locations old ON old.id=i.source
            LEFT JOIN attachment_export_directories origin ON origin.id=old.folder
            LEFT JOIN attachment_export_locations l ON l.id=i.location AND l.removed IS NULL
            WHERE i.job=?1 AND i.id>?2 AND (?3='' OR {state}) ORDER BY i.id LIMIT 51");
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map(params![id, self.after, self.status], |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "path": r.get::<_, String>(2)?,
            "status": r.get::<_, String>(3)?, "kind": r.get::<_, Option<String>>(4)?, "error": r.get::<_, Option<String>>(5)?,
            "location": r.get::<_, Option<i64>>(6)?, "source": r.get::<_, Option<i64>>(7)?,
            "oldPath": r.get::<_, Option<String>>(8)?, "oldName": r.get::<_, Option<String>>(9)?,
            "base": r.get::<_, String>(10)?, "attachment": r.get::<_, String>(11)?, "cancellable": r.get::<_, bool>(12)?,
            "unverified": r.get::<_, bool>(13)?, "folder": r.get::<_, String>(14)?, "canShelve": r.get::<_, bool>(15)?,
            "originalName": r.get::<_, String>(16)?
        })))?;
        let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = items.len() > 50;
        items.truncate(50);
        Ok(json!({"job":summary,"items":items,"hasMore":more}))
    }
}
pub(super) async fn detail(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Query(q): Query<Positions>,
) -> Result<Response> {
    access
        .run(move |service, _| service.db(|db| q.page(db, &id)))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute(
            "INSERT INTO attachment_export_directories VALUES ('a','A')",
            [],
        )
        .unwrap();
        db
    }
    #[test]
    fn summary_and_active_page_use_ordered_indexes() -> Result<()> {
        let db = database();
        for (sql, index) in [
            (COUNTS, "export_items_attention"),
            (
                "SELECT id FROM attachment_export_jobs WHERE finished IS NULL ORDER BY created DESC,rowid DESC LIMIT 21",
                "export_jobs_finished_created",
            ),
        ] {
            let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let plan = stmt
                .query_map([], |r| r.get::<_, String>(3))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .join(" ");
            assert!(
                plan.contains(index) && !plan.contains("TEMP B-TREE"),
                "{plan}"
            );
        }
        Ok(())
    }
    #[test]
    fn stable_cursor_and_attention_beyond_first_page() -> Result<()> {
        let db = database();
        let mut previous = 0;
        for size in [0, 1, 20, 21, 100, 1000, 10000] {
            for n in previous..size {
                let id = n.to_string();
                db.execute(
                    "INSERT INTO attachment_export_jobs VALUES(?,'key',1,0,2)",
                    [&id],
                )?;
                db.execute("INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status)
                    VALUES(?,'m','e','x','Report.PDF','a',1,0,?)",[id.as_str(),if n==0 {"failed"} else {"done"}])?;
            }
            previous = size;
            let start = std::time::Instant::now();
            let page = Filter::default().page(&db)?;
            let summary = counts(&db)?;
            eprintln!("{size} tasks, first page and summary {:?}", start.elapsed());
            assert_eq!(page["items"].as_array().unwrap().len(), size.min(20));
            assert_eq!(page["hasMore"], size > 20);
            assert_eq!(summary["attention"], usize::from(size > 0));
            assert_eq!(page["attention"], summary["attention"]);
        }
        let filter = Filter {
            group: "attention".into(),
            name: "pdf".into(),
            folder_id: "a".into(),
            status: "failed".into(),
            ..Default::default()
        };
        assert_eq!(filter.page(&db)?["items"][0]["id"], "0");
        let mut query = Filter::default();
        let mut seen = HashSet::new();
        loop {
            let page = query.page(&db)?;
            assert_eq!(page["attention"], 1);
            for item in page["items"].as_array().unwrap() {
                assert!(seen.insert(item["id"].clone()));
            }
            if seen.len() == 20 {
                db.execute(
                    "INSERT INTO attachment_export_jobs VALUES('later','key',1,0,NULL)",
                    [],
                )?;
                db.execute("INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent)
                    VALUES('later','m','e','x','Later','a',1,0)",[])?;
            }
            let Some(next) = page["next"].as_str() else {
                break;
            };
            query.cursor = next.into();
        }
        assert_eq!(seen.len(), 10000);
        assert!(!seen.contains(&json!("later")));
        assert_eq!(counts(&db)?["active"], 1);
        db.execute(
            "UPDATE attachment_export_items SET error='unverified',pending=? WHERE job='0'",
            [json!({"name":"Report (1).PDF"}).to_string()],
        )?;
        let pending = Filter {
            name: "Report (1).pdf".into(),
            status: "unverified".into(),
            ..Default::default()
        };
        assert_eq!(pending.page(&db)?["items"][0]["id"], "0");
        Ok(())
    }
    #[test]
    fn attention_matches_the_filtered_position_across_groups() -> Result<()> {
        let db = database();
        db.execute_batch("INSERT INTO attachment_export_directories VALUES ('b','B');
            INSERT INTO attachment_export_jobs VALUES ('one','key',10,0,20),('two','key',11,1,NULL),('hidden','key',12,0,22);
            INSERT INTO attachment_export_hidden VALUES ('hidden');
            INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status) VALUES
                ('one','m','e','x','Report.pdf','a',0,0,'done'),
                ('one','m','e','x','Report.pdf','b',0,0,'failed'),
                ('one','m','e','y','Photo.png','b',0,0,'failed'),
                ('two','n','f','z','Photo.png','b',0,0,'waiting'),
                ('hidden','m','e','y','Photo.png','b',0,0,'failed');")?;
        let mut filter = Filter {
            group: "attention".into(),
            folder_id: "a".into(),
            ..Default::default()
        };
        let page = filter.page(&db)?;
        assert_eq!(page["items"], json!([]));
        assert_eq!(page["attention"], 0);
        assert_eq!(counts(&db)?["attention"], 2);
        filter.folder_id = "b".into();
        let page = filter.page(&db)?;
        assert_eq!(page["attention"], 2);
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
        assert_eq!(page["items"][1]["done"], 1);
        filter.group = "finished".into();
        let page = filter.page(&db)?;
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["attention"], 2);
        filter.group = "attention".into();
        filter.status = "done".into();
        assert_eq!(filter.page(&db)?["attention"], 0);
        filter.status = "failed".into();
        filter.name = "report".into();
        filter.folder = "B".into();
        filter.account = "m".into();
        filter.migration = Some(false);
        filter.since = 10;
        filter.until = Some(11);
        assert_eq!(filter.page(&db)?["attention"], 1);
        filter.until = Some(10);
        assert_eq!(filter.page(&db)?["attention"], 0);
        Ok(())
    }
    #[test]
    fn thousand_positions_and_grouping() -> Result<()> {
        let db = database();
        let input = jobs::Input {
            account: "m".into(),
            email: "e".into(),
            attachment: "x".into(),
            base: "same.png".into(),
            original: None,
            folder: "a".into(),
            follow: true,
            independent: true,
            source: None,
        };
        jobs::enqueue(&db, "one", "key", &vec![input; 1000], false)?;
        db.execute(
            "UPDATE attachment_export_items SET status='waiting' WHERE id<3",
            [],
        )?;
        assert_eq!(counts(&db)?["attention"], 1);
        let mut q = Positions::default();
        for n in 1..=20 {
            let page = q.page(&db, "one")?;
            assert_eq!(page["job"]["attachments"], 1);
            assert_eq!(page["job"]["cancellable"], 1000);
            assert_eq!(page["items"].as_array().unwrap().len(), 50);
            assert_eq!(page["hasMore"], n != 20);
            q.after = page["items"][49]["id"].as_i64().unwrap();
            assert_eq!(q.after, n * 50);
        }
        Ok(())
    }
}
