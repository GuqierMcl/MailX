//! File records outlive queue history and the original message.
use super::{
    jobs::Input,
    storage::{Pending, Stamp},
    *,
};
use rusqlite::{Row, params};
use unicode_normalization::UnicodeNormalization;

pub(super) const SELECT: &str = "SELECT l.id,l.folder,l.name,l.identity,f.digest,f.size,l.kind,l.follow_default,l.independent,
    f.account,f.email,f.attachment,f.base,d.path,l.created,l.removing,f.original,l.parent FROM attachment_export_locations l";
pub(super) const JOINS: &str = " JOIN attachment_export_files f ON f.id=l.file JOIN attachment_export_directories d ON d.id=l.folder";
// An absent name can still belong to an unfinished publication or removal.
// Only the item that reserved it may attempt the rename again.
const RESERVED: &str =
    "SELECT json_extract(pending,'$.name'),json_extract(pending,'$.stamp.identity')
    FROM attachment_export_items
    WHERE pending IS NOT NULL AND json_extract(pending,'$.parent')=?1 AND id IS NOT ?2
    UNION ALL SELECT name,identity FROM attachment_export_locations INDEXED BY export_removals
    WHERE parent=?1 AND removed IS NULL AND removing IS NOT NULL";
const RETIRE_ENTRY: &str = "UPDATE attachment_export_locations SET removed=unixepoch()
    WHERE parent=? AND name=? AND removed IS NULL AND removing IS NULL";
pub(super) struct Location {
    pub id: i64,
    pub input: Input,
    pub name: String,
    pub stamp: Stamp,
    pub parent: String,
    pub removing: Option<String>,
}
impl Location {
    pub fn row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            name: r.get(2)?,
            removing: r.get(15)?,
            parent: r.get(17)?,
            stamp: Stamp {
                identity: r.get(3)?,
                digest: r.get(4)?,
                size: r.get::<_, i64>(5)? as u64,
            },
            input: Input {
                folder: r.get(1)?,
                follow: r.get(7)?,
                independent: r.get(8)?,
                account: r.get(9)?,
                email: r.get(10)?,
                attachment: r.get(11)?,
                base: r.get(12)?,
                original: r.get(16)?,
                source: None,
            },
        })
    }
    pub fn load(db: &Connection, id: i64) -> Result<Self> {
        db.query_row(
            &format!("{SELECT}{JOINS} WHERE l.id=? AND l.removed IS NULL"),
            [id],
            Self::row,
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Failure::Missing,
            _ => e.into(),
        })
    }
    pub fn reserved(db: &Connection, parent: &str, name: &str, owner: Option<i64>) -> Result<bool> {
        Self::conflicts(db, parent, name, owner, None)
    }
    fn conflicts(
        db: &Connection,
        parent: &str,
        name: &str,
        owner: Option<i64>,
        existing: Option<&str>,
    ) -> Result<bool> {
        // Only compare outstanding operations in this directory. Case and
        // canonical spelling may be equivalent on an otherwise empty share.
        // Keep the actual filename unchanged for publishing and display.
        let spelling = |s: &str| {
            s.nfc()
                .flat_map(char::to_lowercase)
                .flat_map(char::to_uppercase)
                .nfc()
                .collect::<String>()
        };
        let mut stmt = db.prepare_cached(RESERVED)?;
        let mut rows = stmt.query(params![parent, owner])?;
        let mut key = None;
        while let Some(row) = rows.next()? {
            let held: String = row.get(0)?;
            if held == name {
                return Ok(true);
            }
            // Case-sensitive shares may already contain both spellings. An
            // independent location must still pass the usual on-disk checks.
            if let Some(identity) = existing
                && row.get::<_, String>(1)? != identity
            {
                continue;
            }
            if *key.get_or_insert_with(|| spelling(name)) == spelling(&held) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    // A pending publish could already have replaced this location on disk.
    pub fn require_settled(&self, db: &Connection) -> Result<()> {
        if Self::conflicts(
            db,
            &self.parent,
            &self.name,
            None,
            Some(&self.stamp.identity),
        )? {
            return Err(Failure::Unverified);
        }
        Ok(())
    }
    pub fn has_reusable(db: &Connection, input: &Input) -> Result<bool> {
        let sql = "SELECT EXISTS(SELECT 1 FROM attachment_export_files f
                   JOIN attachment_export_locations l ON l.file=f.id
                   WHERE f.account=? AND f.email=? AND f.attachment=?
                   AND l.removed IS NULL AND l.removing IS NULL
                   AND ((l.folder=? AND (NOT ? OR l.independent))
                        OR (NOT ? AND NOT l.independent)))";
        Ok(db.query_row(
            sql,
            params![
                input.account,
                input.email,
                input.attachment,
                input.folder,
                input.independent,
                input.independent
            ],
            |r| r.get(0),
        )?)
    }
    pub fn candidates(db: &Connection, input: &Input, digest: &str) -> Result<Vec<Self>> {
        let mut stmt = db.prepare(&format!(
            "{SELECT}{JOINS} WHERE f.account=? AND f.email=? AND f.attachment=? AND f.digest=?
            AND l.removed IS NULL AND l.removing IS NULL ORDER BY (l.folder=?) DESC,l.id DESC"
        ))?;
        let rows = stmt.query_map(
            params![
                input.account,
                input.email,
                input.attachment,
                digest,
                input.folder
            ],
            Self::row,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn insert(db: &Connection, input: &Input, p: &Pending) -> Result<i64> {
        let file_sql =
            "INSERT INTO attachment_export_files(account,email,attachment,base,digest,size,original)
            VALUES (?,?,?,?,?,?,?) ON CONFLICT(account,email,attachment,digest)
            DO UPDATE SET base=excluded.base, original=coalesce(excluded.original,original) RETURNING id";
        let size = i64::try_from(p.stamp.size).map_err(|_| Failure::Invalid)?;
        let file: i64 = db.query_row(
            file_sql,
            params![
                input.account,
                input.email,
                input.attachment,
                input.base,
                p.stamp.digest,
                size,
                input.original
            ],
            |r| r.get(0),
        )?;
        // A verified publication supersedes the old, now absent directory entry.
        // Its old location id must not authorize cleanup of this new publication.
        db.execute(RETIRE_ENTRY, params![p.parent, p.name])?;
        let sql="INSERT INTO attachment_export_locations(file,folder,name,identity,kind,follow_default,independent,created,parent)
                 VALUES (?,?,?,?,?,?,?,unixepoch(),?)";
        db.execute(
            sql,
            params![
                file,
                input.folder,
                p.name,
                p.stamp.identity,
                p.kind,
                input.follow,
                input.independent,
                p.parent
            ],
        )?;
        Ok(db.last_insert_rowid())
    }
}

#[test]
fn a_reserved_spelling_does_not_block_an_independent_existing_file() -> Result<()> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    db.execute(
        "INSERT INTO attachment_export_directories VALUES ('a','A')",
        [],
    )?;
    db.execute(
        "INSERT INTO attachment_export_files (account,email,attachment,base,digest,size)
        VALUES ('m','e','p','invoice.txt','hash',4)",
        [],
    )?;
    db.execute("INSERT INTO attachment_export_locations(file,folder,name,identity,kind,follow_default,independent,created,parent,removing)
        VALUES (1,'a','invoice.txt','1:1','copy',0,1,0,'dir','held'),
               (1,'a','INVOICE.TXT','1:2','copy',0,1,0,'dir',NULL)", [])?;
    let mut existing = Location::load(&db, 2)?;
    assert!(Location::reserved(
        &db,
        &existing.parent,
        &existing.name,
        None
    )?);
    existing.require_settled(&db)?;
    existing.stamp.identity = "1:1".into();
    assert_eq!(existing.require_settled(&db), Err(Failure::Unverified));
    Ok(())
}

#[test]
fn active_entry_checks_use_the_unique_index_without_statistics() -> Result<()> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    for (sql, index) in [
        (RETIRE_ENTRY, "export_live_entry"),
        (RESERVED, "export_publications"),
        (RESERVED, "export_removals"),
    ] {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let args = vec!["key"; stmt.parameter_count()];
        let plan = stmt
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join(" ");
        assert!(
            plan.contains(index)
                && !plan.contains("SCAN attachment_export_locations")
                && !plan.contains("SCAN attachment_export_items")
                && !plan.contains("SCAN l ")
                && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
    }
    Ok(())
}
