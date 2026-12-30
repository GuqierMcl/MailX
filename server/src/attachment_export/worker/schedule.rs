//! Probe once per unavailable mount, before changing any waiting item to running.
use super::*;

pub(super) struct Next {
    pub id: i64,
    pub folder: String,
    pub source: Option<String>,
}
impl Next {
    pub fn select(db: &Connection) -> Result<Option<Self>> {
        // Recovery of a rename or cancellation only needs the destination.
        let sql = "SELECT i.id,i.folder,old.folder FROM attachment_export_items i
            LEFT JOIN attachment_export_locations old ON i.source=old.id
                AND i.status!='cancelling' AND json_type(i.pending,'$.temp') IS NULL
            WHERE i.status IN ('queued','running','waiting','cancelling') AND i.wake<=unixepoch()
            AND NOT EXISTS (SELECT 1 FROM attachment_export_pauses p
                WHERE p.folder IN ('',i.folder,old.folder) AND p.wake>unixepoch())
            ORDER BY i.wake,i.id LIMIT 1";
        Ok(db
            .query_row(sql, [], |r| {
                Ok(Self {
                    id: r.get(0)?,
                    folder: r.get(1)?,
                    source: r.get(2)?,
                })
            })
            .optional()?)
    }
    pub fn take(&self, db: &Connection) -> Result<Option<Item>> {
        db.execute(
            "DELETE FROM attachment_export_pauses WHERE folder IN ('',?,?)",
            params![self.folder, self.source],
        )?;
        Item::take(db, self.id)
    }
}

impl Service {
    // Directory lookups above the claim can block long enough for shutdown to
    // start. Commit a claim only if it wins the race at this transaction.
    pub(super) fn claim_after_probe(&self, next: &Next) -> Result<Option<Item>> {
        self.db(|db| {
            if self.worker.stop.load(Ordering::Acquire) {
                return Ok(None);
            }
            let tx = immediate(db)?;
            let item = next.take(&tx)?;
            if self.worker.stop.load(Ordering::Acquire) {
                return Ok(None);
            }
            tx.commit()?;
            Ok(item)
        })
    }
    pub(super) fn pause(&self, folder: &str, runtime: &InstanceRuntime) -> Result<bool> {
        // An empty id identifies the shared root. A missing subdirectory must not
        // block other folders, including unrelated migration sources.
        let scope = if matches!(self.root(), Err(Failure::Offline)) {
            ""
        } else {
            folder
        };
        if self.db(|db| defer(db, scope))? {
            runtime.emit_sse("attachment-export", json!({}));
        }
        Ok(true)
    }
}
fn defer(db: &Connection, scope: &str) -> Result<bool> {
    let tx = immediate(db)?;
    tx.execute(
        "INSERT INTO attachment_export_pauses(folder,delay,wake) VALUES(?,15,unixepoch()+15)
        ON CONFLICT(folder) DO UPDATE SET delay=min(delay*2,300),wake=unixepoch()+min(delay*2,300)",
        [scope],
    )?;
    let waiting = tx.execute(WAIT, [scope])?;
    let cleaning = tx.execute(CLEANING, [scope])?;
    tx.commit()?;
    Ok(waiting + cleaning > 0)
}

// Match the work index predicate explicitly. SQLite does not infer that
// queued/running or cancelling alone are subsets of those active states.
const WAIT: &str = "UPDATE attachment_export_items SET status='waiting',wake=0
        WHERE status IN ('queued','running','waiting','cancelling')
        AND status IN ('queued','running') AND (?1='' OR folder=?1 OR
            (json_type(pending,'$.temp') IS NULL AND source IN
            (SELECT id FROM attachment_export_locations WHERE folder=?1)))";
const CLEANING: &str = "UPDATE attachment_export_items SET error='offline'
        WHERE status IN ('queued','running','waiting','cancelling')
        AND status='cancelling' AND error IS NOT 'offline' AND (?1='' OR folder=?1)";

#[test]
fn outage_updates_use_the_active_work_index_without_statistics() -> Result<()> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    for sql in [WAIT, CLEANING, PAUSE_UNMOUNTED] {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let plan = stmt
            .query_map(
                rusqlite::params_from_iter(std::iter::repeat_n("folder", stmt.parameter_count())),
                |r| r.get::<_, String>(3),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(" ");
        assert!(plan.contains("export_items_work"), "{plan}");
    }
    Ok(())
}

#[test]
fn root_outage_is_coalesced_and_does_not_repeat_state_events() -> Result<()> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    db.execute_batch("INSERT INTO attachment_export_jobs VALUES ('j','x',1,0,NULL);
        INSERT INTO attachment_export_items(job,account,email,attachment,base,folder,follow_default,independent,status) VALUES
        ('j','m','e','p','x','a',0,0,'queued'),('j','m','e','p','x','b',0,0,'running'),('j','m','e','p','x','c',0,0,'done');")?;
    assert!(defer(&db, "")?);
    assert!(Next::select(&db)?.is_none());
    assert!(!defer(&db, "")?);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM attachment_export_items WHERE status='waiting'",
            [],
            |r| r.get::<_, u32>(0)
        )?,
        2
    );
    db.execute("UPDATE attachment_export_pauses SET wake=0", [])?;
    Next::select(&db)?.unwrap().take(&db)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM attachment_export_pauses", [], |r| r
            .get::<_, u32>(
            0
        ))?,
        0
    );
    Ok(())
}
