//! The ordinary inbox and backup history have independent lifetimes. Only
//! an unchanged link to a usable position can authorize default cleanup.
use crate::{
    AppError,
    storage::bodies::{BlobStore, StoredBlob},
};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

pub(super) const PRESENT: u8 = 1;
pub(super) const DELETED: u8 = 2;
pub(super) const UNKNOWN: u8 = 4;

pub(super) struct Evidence {
    pub version: i64,
    pub size: i64,
    pub risk: u8,
    pub proof: String,
    pub covered: bool,
    pub available: Vec<String>,
    pub verified: Option<StoredBlob>,
}

// The historical memberships include superseded positions. Evaluate each
// delivery against its current link, counting a multi-label copy only once.
const POSITIONS: &str = r#"WITH positions AS (
    SELECT copy_id,message_id,position_version,content_version FROM mail_backup_links WHERE copy_id=?1
    UNION ALL SELECT t.copy_id,t.message_id,t.position_version,t.content_version FROM mail_backup_trash_links t
      JOIN messages live ON live.id=t.message_id AND live.folder_id=t.folder_id AND live.uid_validity=t.generation AND live.uid=t.uid
      WHERE t.copy_id=?1)
SELECT json_array(h.original_id,h.content_version,l.position_version,l.content_version,m.folder_id,m.uid_validity,m.uid,
        h.folder_id,h.generation,h.uid,h.position_version),m.remote_state,
    c.conflict_key IS NULL AND c.is_current=1 AND s.detached_at IS NULL
    AND m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
    AND NOT (b.is_partial IS 0 AND (b.raw_sha256<>c.raw_sha256 OR b.raw_size<>c.raw_size))
    AND (c.object_key IS NULL OR (
      NOT EXISTS(SELECT 1 FROM mail_backup_copies other WHERE other.source_id=c.source_id
        AND other.object_key=c.object_key AND other.is_current=1 AND other.trashed_at IS NULL
        AND (other.raw_sha256<>c.raw_sha256 OR other.raw_size<>c.raw_size))
      AND NOT EXISTS(SELECT 1 FROM mail_backup_copies other WHERE other.source_id=c.source_id AND other.conflict_key=c.object_key)))
    AND l.position_version=coalesce(v.position_version,0) AND l.content_version=coalesce(v.content_version,0)
    AND l.content_version=h.content_version
    AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x WHERE x.message_id=l.message_id
        AND x.source_id=c.source_id AND x.content_version=l.content_version)
    AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id)
    AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=m.id)
    AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=m.id)
    AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
    AND NOT EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id AND conflicted=1),
    f.role IN ('inbox','sent','drafts','archive','junk') AND f.origin='remote' AND f.move_retention=0
    AND f.selectable=1 AND m.sync_link_state='linked' AND m.remote_state='present'
    AND NOT EXISTS(SELECT 1 FROM json_each(m.flags) WHERE value='\Deleted' COLLATE NOCASE)
    AND CASE s.backend WHEN 'pop3' THEN f.role='inbox' AND m.body_retention='authoritative'
        AND m.body_state='ready' AND b.is_partial=0 AND b.raw_size=c.raw_size AND b.raw_sha256=c.raw_sha256
        WHEN 'imapSmtp' THEN u.uid_validity=m.uid_validity AND u.uid_validity>0 AND m.uid>0
        WHEN 'graph' THEN u.uid_validity=m.uid_validity AND EXISTS(SELECT 1 FROM graph_items g
            WHERE g.account_id=m.account_id AND g.mailbox_source_id=m.mailbox_source_id
              AND g.folder_id=m.folder_id AND g.uid=m.uid AND length(g.change_key)>0)
        WHEN 'ews' THEN u.uid_validity=m.uid_validity AND EXISTS(SELECT 1 FROM ews_items e
            WHERE e.account_id=m.account_id AND e.mailbox_source_id=m.mailbox_source_id
              AND e.folder_id=m.folder_id AND e.uid=m.uid AND length(e.change_key)>0)
        ELSE 0 END,
    s.backend='pop3',
    c.trashed_at IS NULL AND m.remote_state='present' AND m.sync_link_state='linked'
    AND f.origin='remote' AND f.selectable=1 AND f.move_retention=0
    AND EXISTS(SELECT 1 FROM mail_backup_policy_folders x JOIN mail_backup_policies p USING(source_id)
        WHERE x.folder_id=m.folder_id AND p.source_id=c.source_id AND p.state<>'off'
        AND (p.since IS NULL OR d.original_at>=p.since)),m.id
FROM mail_backup_copies c JOIN mail_backup_memberships h ON h.copy_id=c.id
JOIN mail_backup_sources s ON s.id=c.source_id
LEFT JOIN positions l ON l.message_id=h.original_id AND l.copy_id=c.id
LEFT JOIN messages m ON m.id=l.message_id LEFT JOIN message_versions v ON v.message_id=m.id
LEFT JOIN folders f ON f.id=m.folder_id LEFT JOIN folder_sync_cursors u ON u.folder_id=m.folder_id
LEFT JOIN message_bodies b ON b.message_id=m.id LEFT JOIN message_original_dates d ON d.message_id=m.id
WHERE c.id=?1 ORDER BY h.original_id,h.folder_id,h.generation,h.uid,h.content_version"#;

// The final transaction reuses a digest check made just before acquiring the
// writer. Re-read the independent body reference and position under lock.
pub(super) enum Check<'a> {
    Read(&'a BlobStore),
    Recheck(Option<&'a StoredBlob>),
}

pub(super) fn inspect(
    db: &Connection,
    id: &str,
    check: Check<'_>,
) -> Result<Option<Evidence>, AppError> {
    let Some((version, blob)) = db
        .prepare_cached("SELECT version,raw_sha256,raw_size FROM mail_backup_copies WHERE id=?1")?
        .query_row([id], |r| {
            Ok((
                r.get(0)?,
                StoredBlob {
                    sha256: r.get(1)?,
                    size: r.get::<_, u32>(2)?.into(),
                },
            ))
        })
        .optional()?
    else {
        return Ok(None);
    };
    let mut stmt = db.prepare_cached(POSITIONS)?;
    let mut rows = stmt.query([id])?;
    let mut hash = Sha256::new();
    let mut available = Vec::new();
    let mut deleted = true;
    let mut any = false;
    let mut covered = false;
    let mut verified = None;
    while let Some(r) = rows.next()? {
        any = true;
        hash.update(r.get::<_, String>(0)?.as_bytes());
        let linked = r.get::<_, Option<bool>>(2)?.unwrap_or(false);
        deleted &= linked && r.get::<_, Option<String>>(1)?.as_deref() == Some("deleted");
        // A selectable custom folder can refill even when its unknown
        // role disqualifies the copy from default or automatic deletion.
        covered |= linked && r.get::<_, Option<bool>>(5)?.unwrap_or(false);
        if !linked || !r.get::<_, Option<bool>>(3)?.unwrap_or(false) {
            continue;
        }
        if r.get::<_, bool>(4)? {
            let readable = match check {
                Check::Read(files) => files.verify_for_use(&blob).unwrap_or(false),
                Check::Recheck(prior) => prior == Some(&blob),
            };
            if !readable {
                continue;
            }
            verified = Some(blob.clone());
        }
        available.push(r.get(6)?);
    }
    let risk = if !available.is_empty() {
        PRESENT
    } else if any && deleted {
        DELETED
    } else {
        UNKNOWN
    };
    Ok(Some(Evidence {
        version,
        size: blob.size as i64,
        risk,
        proof: format!("{:x}", hash.finalize()),
        covered,
        verified,
        available,
    }))
}
