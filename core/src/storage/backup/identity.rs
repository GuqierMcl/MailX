//! Reconcile a newly observed object number with previously saved deliveries.
//! A number can never authorize an unbound source or a stale content version.
use crate::storage::{
    message_identity::{self, Evidence},
    messages::SyncTarget,
};
use crate::{AppError, mail::compatibility::ProviderIdentity};
use rusqlite::{Connection, OptionalExtension, params};

struct Candidate {
    id: String,
    digest: String,
    size: i64,
    usable: bool,
    key: Option<String>,
}

/// Check protected originals against every possible IMAP donor. A Gmail
/// number binds all labels to one delivery. EMAILID only permits a loan,
/// so a contradiction must not merge or revoke unrelated deliveries.
pub(in crate::storage) fn invalidate_other_labels(
    db: &Connection,
    message: &str,
) -> Result<(), AppError> {
    super::movement::check_late_original(db, message)?;
    // The number may be inherited from the absorbed destination or arrive
    // later. Isolate only this position before it can supply another item.
    if let Some((account,source)) = db.prepare_cached(
        "SELECT p.account_id,p.mailbox_source_id FROM mail_backup_move_conflicts x
         JOIN message_versions v ON v.message_id=x.message_id AND v.content_version=x.content_version
         JOIN message_provider_identities p ON p.message_id=x.message_id AND p.conflicted=0
         JOIN mail_backup_sources s ON s.id=x.source_id AND s.detached_at IS NULL
            AND s.account_id=p.account_id AND s.mailbox_source_id=p.mailbox_source_id
         WHERE x.message_id=?1",
    )?.query_row([message], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?))).optional()? {
        return crate::storage::originals::isolate_in(db, message, &account, &source);
    }
    // Numbering can arrive after the bytes, even for the position already
    // in trash. Start at the newly observed position and check both sides
    // of that relation. Never require an active backup or a stored object key.
    let mut stmt = db.prepare_cached(
        "WITH labels AS MATERIALIZED (
            SELECT q.message_id,s.id AS source,s.account_id,s.mailbox_source_id,p.kind,p.value FROM message_provider_identities p
            CROSS JOIN mail_backup_sources s ON s.account_id=p.account_id AND s.mailbox_source_id=p.mailbox_source_id
                AND s.detached_at IS NULL
            CROSS JOIN message_provider_identities q ON q.account_id=p.account_id AND q.mailbox_source_id=p.mailbox_source_id
                AND q.kind=p.kind AND q.value=p.value AND q.conflicted=0
            WHERE p.message_id=?1 AND p.conflicted=0),
        protected AS MATERIALIZED (
            SELECT l.message_id,h.raw_sha256,h.raw_size FROM labels l
              CROSS JOIN mail_backup_items i ON i.current_id=l.message_id
                AND i.state IN ('queued','working','waiting')
              CROSS JOIN mail_backup_blob_holds h ON h.owner_kind='item' AND h.owner_id=i.id AND h.source_id=l.source
              LEFT JOIN message_versions v ON v.message_id=l.message_id
              WHERE coalesce(i.current_position,i.position_version)=coalesce(v.position_version,0)
                AND i.content_version=coalesce(v.content_version,0) AND coalesce(i.current_content,i.content_version)=i.content_version
            UNION ALL
            SELECT l.message_id,c.raw_sha256,c.raw_size FROM labels l CROSS JOIN mail_backup_links a ON a.message_id=l.message_id
              CROSS JOIN mail_backup_copies c ON c.id=a.copy_id AND c.source_id=l.source
              WHERE c.trashed_at IS NULL AND c.is_current=1
            UNION ALL
            SELECT l.message_id,c.raw_sha256,c.raw_size FROM labels l CROSS JOIN mail_backup_trash_links t ON t.message_id=l.message_id
              CROSS JOIN mail_backup_copies c ON c.id=t.copy_id AND c.source_id=l.source
              WHERE c.trashed_at IS NOT NULL),
        known AS (
            SELECT raw_sha256,raw_size FROM protected UNION ALL
            SELECT b.raw_sha256,b.raw_size FROM labels l CROSS JOIN message_bodies b ON b.message_id=l.message_id
              WHERE b.is_partial=0)
        SELECT l.message_id,l.account_id,l.mailbox_source_id,
            CASE l.kind WHEN 'gmail_message_id' THEN 'gmail:' ELSE 'imap_emailid:' END || l.value
        FROM labels l WHERE
            ((l.kind='gmail_message_id' OR l.message_id IN (SELECT message_id FROM protected))
            AND EXISTS (SELECT 1 FROM (SELECT * FROM protected LIMIT 1) p CROSS JOIN known k
              WHERE k.raw_sha256<>p.raw_sha256 OR k.raw_size<>p.raw_size))
            OR (l.kind='gmail_message_id' AND EXISTS(SELECT 1 FROM mail_backup_copies c
                WHERE c.source_id=l.source AND c.conflict_key='gmail:'||l.value))",
    )?;
    // Compare against one protected original. If any bytes disagree, none
    // of these positions can lend its bytes, even after both caches vanish.
    let disputes = stmt
        .query_map([message], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, account, source, key) in disputes {
        db.prepare_cached(
            "DELETE FROM mail_backup_trash_links WHERE copy_id IN
            (SELECT copy_id FROM mail_backup_trash_links WHERE message_id=?1)",
        )?
        .execute([&id])?;
        // Keep a canonical key for labels numbered later, before the A2
        // isolation trigger removes the live link. Never edit a frozen batch.
        revoke(db, &id, &key)?;
        crate::storage::originals::isolate_in(db, &id, &account, &source)?;
    }
    Ok(())
}

fn revoke(db: &Connection, message: &str, key: &str) -> Result<(), AppError> {
    db.prepare_cached("UPDATE mail_backup_copies SET conflict_key=?2,object_key=NULL,version=version+1
        WHERE id=(SELECT copy_id FROM mail_backup_links WHERE message_id=?1) AND conflict_key IS NULL")?
        .execute([message,key])?;
    db.prepare_cached("DELETE FROM mail_backup_links WHERE copy_id=(SELECT copy_id FROM mail_backup_links WHERE message_id=?1)")?
        .execute([message])?;
    Ok(())
}

pub(in crate::storage) fn observe(
    db: &Connection,
    target: &SyncTarget,
    message: &str,
) -> Result<(), AppError> {
    invalidate_other_labels(db, message)?;
    // A task may finish from its own hold after the number was isolated.
    // Preserve the delivery but do not certify it for reuse or expiry.
    let isolated = db
        .prepare_cached(
            "SELECT CASE kind WHEN 'gmail_message_id' THEN 'gmail:' ELSE 'imap_emailid:' END ||value
            FROM message_provider_identities WHERE message_id=?1 AND conflicted=1",
        )?
        .query_row([message], |r| r.get::<_, String>(0))
        .optional()?;
    if let Some(key) = isolated {
        return revoke(db, message, &key);
    }
    let Some(source) = db
        .prepare_cached(
            "SELECT s.id FROM mail_backup_sources s
        WHERE s.account_id=?1 AND s.mailbox_source_id=?2 AND s.detached_at IS NULL
        AND EXISTS (SELECT 1 FROM mail_backup_links WHERE source_id=s.id)",
        )?
        .query_row(params![target.account_id, target.mailbox_source_id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let Some(selected) = message_identity::positions(
        db,
        &target.account_id,
        &target.mailbox_source_id,
        &[message],
        false,
    )?
    .remove(message) else {
        return Ok(());
    };
    let Evidence::Imap(ProviderIdentity::Gmail(number)) = selected.evidence else {
        return Ok(());
    };
    if !selected.linked || selected.pending {
        return Ok(());
    }
    let targets = message_identity::resolve_message_targets(db, &selected)?;
    let key = format!("gmail:{number}");
    let mut copies = Vec::new();
    let mut stmt = db.prepare_cached(
        "SELECT c.id,c.raw_sha256,c.raw_size,c.health='healthy' AND c.conflict_key IS NULL,c.object_key
        FROM mail_backup_links l JOIN mail_backup_copies c ON c.id=l.copy_id
        WHERE l.message_id=?1 AND l.source_id=?2 AND l.position_version=?3 AND l.content_version=?4
        AND c.is_current=1 AND c.trashed_at IS NULL")?;
    for position in std::iter::once(&selected).chain(&targets.content) {
        if position.pending || !targets.local.contains(&position.id) {
            continue;
        }
        if let Some(copy) = stmt
            .query_row(
                params![
                    position.id,
                    source,
                    position.position_version,
                    position.content_version
                ],
                |r| {
                    Ok(Candidate {
                        id: r.get(0)?,
                        digest: r.get(1)?,
                        size: r.get(2)?,
                        usable: r.get(3)?,
                        key: r.get(4)?,
                    })
                },
            )
            .optional()?
        {
            copies.push(copy);
        }
    }
    copies.sort_by(|a, b| b.key.is_some().cmp(&a.key.is_some()).then(a.id.cmp(&b.id)));
    copies.dedup_by(|a, b| a.id == b.id);
    let Some(first) = copies.first() else {
        return Ok(());
    };
    // A prior holder without a current link is not evidence for this merge.
    let holder = db
        .query_row(
            "SELECT id FROM mail_backup_copies WHERE source_id=?1 AND object_key=?2
        AND is_current=1 AND trashed_at IS NULL",
            params![source, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let ambiguous = targets.local.len() == 1
        && message_identity::find_related_messages(db, &selected)?.len() > 1;
    let disputed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM mail_backup_copies WHERE source_id=?1 AND conflict_key=?2)",
        params![source, key],
        |r| r.get(0),
    )?;
    if ambiguous
        || disputed
        || holder.as_ref().is_some_and(|id| id != &first.id)
        || copies.iter().any(|c| {
            !c.usable
                || c.digest != first.digest
                || c.size != first.size
                || c.key.as_ref().is_some_and(|v| v != &key)
        })
    {
        for id in copies.iter().map(|c| &c.id).chain(holder.as_ref()) {
            db.execute(
                "UPDATE mail_backup_copies SET conflict_key=?1,object_key=NULL,version=version+1
                 WHERE id=?2 AND conflict_key IS NULL",
                params![key, id],
            )?;
            db.execute("DELETE FROM mail_backup_links WHERE copy_id=?1", [id])?;
        }
        return Ok(());
    }
    for duplicate in &copies[1..] {
        merge(db, &first.id, &duplicate.id)?;
    }
    if copies.len() > 1 || first.key.is_none() {
        db.execute(
            "UPDATE mail_backup_copies SET object_key=?1,version=version+1 WHERE id=?2",
            params![key, first.id],
        )?;
    }
    Ok(())
}

pub(super) fn merge(db: &Connection, winner: &str, other: &str) -> Result<(), AppError> {
    // Keep the old paths and every delivery reservation even if its
    // original was deleted. Both references use the same physical file.
    db.execute(
        "UPDATE mail_backup_deliveries SET copy_id=?1 WHERE copy_id=?2",
        params![winner, other],
    )?;
    db.execute(
        "UPDATE mail_backup_memberships SET copy_id=?1 WHERE copy_id=?2",
        params![winner, other],
    )?;
    db.execute(
        "UPDATE mail_backup_links SET copy_id=?1 WHERE copy_id=?2",
        params![winner, other],
    )?;
    merge_results(db, winner, other)
}

pub(super) fn merge_results(db: &Connection, winner: &str, other: &str) -> Result<(), AppError> {
    // Collapse a run's receipts only for a proven identity merge. Cleanup
    // and later loss of a file must leave the historical result intact.
    db.execute(
        "INSERT INTO mail_backup_receipts(run_id,copy_id,added)
         SELECT run_id,?1,added FROM mail_backup_receipts WHERE copy_id=?2
         ON CONFLICT(run_id,copy_id) DO UPDATE SET added=max(added,excluded.added)",
        params![winner, other],
    )?;
    db.execute("DELETE FROM mail_backup_receipts WHERE copy_id=?1", [other])?;
    db.execute(
        "UPDATE mail_backup_items SET copy_id=?1 WHERE copy_id=?2",
        params![winner, other],
    )?;
    db.execute("DELETE FROM mail_backup_copies WHERE id=?1", [other])?;
    Ok(())
}
