//! A header can identify candidates, but the full source must agree.
use super::{Storage, category_backfill::CategoryBackfillStep};
use crate::AppError;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeSet, HashSet};

pub(super) const TABLES: &[&str] = &[
    "message_tags",
    "message_category_overrides",
    "message_assigned_categories",
    "message_snoozes",
    "message_reply_dismissals",
    "message_set_aside",
    "message_archives",
    "message_reply_watches",
    "mail_rule_applied",
];

pub(super) fn key(db: &Connection, id: &str) -> Result<String, AppError> {
    Ok(db
        .prepare_cached("SELECT archive_key FROM organization_keys WHERE message_id=?1")?
        .query_row([id], |r| r.get(0))?)
}

pub(super) const HEADER_CANDIDATES: &str = "SELECT m.id,0 FROM messages m INDEXED BY messages_by_message_id
    JOIN accounts a ON a.id=m.account_id
    WHERE m.account_id=?1 AND m.mailbox_source_id=?2 AND a.mailbox_source_id=?2
      AND m.message_id_header=?3 AND (m.remote_state='present' OR m.id IN (SELECT message_id FROM message_move_resolutions))
    UNION ALL SELECT CASE WHEN o.state<>'unknown' AND o.server_copy_message_id IS NULL THEN o.id END,1
    FROM outbox o JOIN accounts a ON a.id=o.account_id
    WHERE o.account_id=?1 AND a.mailbox_source_id=?2 AND o.message_id IN (?3,'<'||?3||'>')
      AND (o.state IN ('queued','sending','accepted') OR (o.state='unknown' AND o.resolution IS NULL))
      AND o.id IS NOT ?4 AND o.deleted_locally_at IS NULL
      AND (o.server_copy_message_id IS NULL OR (o.state='accepted'
           AND (o.copy_source_id IS NULL OR o.copy_source_id=?2) AND EXISTS (
             SELECT 1 FROM messages r INDEXED BY messages_by_original_message_id
             JOIN folders f ON f.id=r.folder_id AND f.account_id=r.account_id AND f.mailbox_source_id=r.mailbox_source_id
             WHERE r.account_id=?1 AND r.mailbox_source_id=?2 AND r.original_message_id=?3
               AND r.original_message_id IS NOT NULL AND r.message_id_header IS NOT ?3
               AND r.remote_state='present' AND r.sent_identity_policy<>''
               AND lower(r.from_address)=lower(json_extract(o.envelope,'$.from'))
               AND (r.folder_id=o.copy_folder_id OR (o.copy_folder_id IS NULL AND f.role='sent')))))";

// Include the seed and all live positions, even those with a different header
// or a local decision. Any two in one folder invalidate the whole group.
pub(super) const HEADER_MEMBERS: &str = "SELECT m.message_id,m.folder_id,m.value,
        EXISTS(SELECT 1 FROM organization_local l WHERE l.message_id=m.message_id)
    FROM live_object_positions seed CROSS JOIN live_object_positions m
      ON m.account_id=seed.account_id AND m.mailbox_source_id=seed.mailbox_source_id
      AND m.kind=seed.kind AND m.value=seed.value
    WHERE seed.message_id=?1";

/// A header without a unique owner is never evidence of a deletion. Check the
/// source before applying folder, unread, visibility or search predicates.
pub(super) fn unique_header(
    db: &Connection,
    account: &str,
    source: &str,
    header: &str,
) -> Result<Option<String>, AppError> {
    header_owner(db, account, source, header, None)
}

fn header_owner(
    db: &Connection,
    account: &str,
    source: &str,
    header: &str,
    matched_outbox: Option<&str>,
) -> Result<Option<String>, AppError> {
    if header.is_empty() {
        return Ok(None);
    }
    let mut statement = db.prepare_cached(HEADER_CANDIDATES)?;
    let mut rows = statement.query_map(params![account, source, header, matched_outbox], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?))
    })?;
    // Unknown sends and already reconciled provider aliases can block a
    // different delivery, never claim a header. The old reconciliation
    // marker stores an RFC Message-ID, not a server record id.
    let Some((Some(id), outbox)) = rows.next().transpose()? else {
        return Ok(None);
    };
    let Some(second) = rows.next().transpose()? else {
        return Ok(Some(if outbox {
            format!("o:{id}")
        } else {
            key(db, &id)?
        }));
    };
    if outbox || second.1 {
        return Ok(None);
    }
    // Validate folder uniqueness in one pass. Repeatedly probing each folder
    // for another UID is expensive when many deliveries share the labels.
    let mut members = db.prepare_cached(HEADER_MEMBERS)?;
    let mut positions = members.query([&id])?;
    let mut folders = HashSet::new();
    let mut siblings = HashSet::new();
    let mut owner = None;
    while let Some(row) = positions.next()? {
        if !folders.insert(row.get::<_, String>(1)?) {
            return Ok(None);
        }
        if row.get::<_, bool>(3)? {
            continue;
        }
        let member: String = row.get(0)?;
        if member == id {
            owner = Some(format!("p:gmail_message_id:{}", row.get::<_, String>(2)?));
        } else {
            siblings.insert(member);
        }
    }
    if owner.is_none() {
        return Ok(None);
    }
    for row in std::iter::once(Ok(second)).chain(rows) {
        let (id, outbox) = row?;
        if outbox || id.is_none_or(|id| !siblings.contains(&id)) {
            return Ok(None);
        }
    }
    Ok(owner)
}

pub(super) fn decide(
    db: &Connection,
    account: &str,
    source: &str,
    key: &str,
    item: &str,
    removed: bool,
) -> Result<i64, AppError> {
    let version = super::flag_changes::next_operation(db)?;
    db.prepare_cached("INSERT INTO organization_decisions(account_id,mailbox_source_id,archive_key,item,version,removed)
        VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(account_id,mailbox_source_id,archive_key,item)
        DO UPDATE SET version=excluded.version,removed=excluded.removed")?
        .execute(params![account,source,key,item,version,removed])?;
    Ok(version)
}

/// Preserve per-record decisions when a provider number arrives late.
pub(super) fn keep_local(
    db: &Connection,
    account: &str,
    source: &str,
    id: &str,
) -> Result<(), AppError> {
    if has_decisions(db, account, source, &format!("i:{id}"))? {
        db.prepare_cached("INSERT OR IGNORE INTO organization_local VALUES(?1)")?
            .execute([id])?;
    }
    Ok(())
}

/// Removals are decisions too. Replaying an older binding must not undo them.
pub(super) fn has_decisions(
    db: &Connection,
    account: &str,
    source: &str,
    key: &str,
) -> Result<bool, AppError> {
    static QUERY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let sql=QUERY.get_or_init(||{
        let guards=TABLES.iter().copied().chain(["organization_decisions"]).map(|table|
            format!("EXISTS (SELECT 1 FROM {table} WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3)"))
            .collect::<Vec<_>>().join(" OR ");
        format!("SELECT {guards}")
    });
    Ok(db
        .prepare_cached(sql)?
        .query_row(params![account, source, key], |r| r.get(0))?)
}

pub(super) fn clear_orphaned(db: &Connection, id: &str, table: &str) -> Result<(), AppError> {
    let guard = if table == "message_reply_watches" {
        "f.role NOT IN ('drafts','trash','junk')"
    } else {
        "f.role='inbox' AND NOT EXISTS (SELECT 1 FROM message_moves v WHERE v.message_id=m.id)"
    };
    // After expunge the selected row has left the live view. Look up its
    // previously reliable number solely to clear an orphan, never to add one.
    let sql = format!("DELETE FROM {table} WHERE (account_id,mailbox_source_id,archive_key) IN (
         SELECT m.account_id,m.mailbox_source_id,coalesce((SELECT 'p:gmail_message_id:'||p.value
           FROM message_provider_identities p WHERE p.message_id=m.id AND p.kind='gmail_message_id' AND p.conflicted=0
           AND NOT EXISTS (SELECT 1 FROM organization_local WHERE message_id=m.id)),'i:'||m.id)
         FROM messages m WHERE m.id=?1)
         AND NOT EXISTS(SELECT 1 FROM messages m JOIN folders f ON f.id=m.folder_id
           WHERE m.account_id={table}.account_id AND m.mailbox_source_id={table}.mailbox_source_id
             AND m.id IN (SELECT substr({table}.archive_key,3) WHERE {table}.archive_key GLOB 'i:*'
                UNION ALL SELECT message_id FROM organization_objects WHERE account_id={table}.account_id
                AND mailbox_source_id={table}.mailbox_source_id AND kind='gmail_message_id' AND value=substr({table}.archive_key,20))
             AND m.remote_state='present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND f.selectable=1 AND {guard}
             AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id=m.id))");
    db.prepare_cached(&sql)?.execute([id])?;
    Ok(())
}

pub(super) const PIN_RECORD: &str = "INSERT INTO organization_local
    SELECT message_id FROM numbered_record_keys
    WHERE message_id=?1 AND account_id=?2 AND mailbox_source_id=?3 ON CONFLICT DO NOTHING";

pub(super) const SENT_BINDINGS: &str = "SELECT a.mailbox_source_id FROM accounts a WHERE a.id=?1
    AND (EXISTS(SELECT 1 FROM message_tags WHERE account_id=a.id AND mailbox_source_id=a.mailbox_source_id AND archive_key=?2)
      OR EXISTS(SELECT 1 FROM message_reply_watches WHERE account_id=a.id AND mailbox_source_id=a.mailbox_source_id AND archive_key=?2))";

/// An accepted or resent item may become identifiable after the repair pass,
/// or lose its last header when a provider rewrites a Sent copy at startup.
/// For an exact native match count the confirmed pair once, then require
/// every other position in this source to agree with the matched owner.
/// A false result also prevents a previously repaired outbox key from
/// following an arbitrary delivery selected by the Sent display query.
pub(super) fn adopt_sent(
    db: &Connection,
    account: &str,
    outbox: &str,
    message_id: &str,
    native_match: Option<&str>,
) -> Result<bool, AppError> {
    let header = message_id.trim_matches(['<', '>']);
    let old = format!("m:{header}");
    let new = format!("o:{outbox}");
    let mut bindings = db.prepare_cached(SENT_BINDINGS)?;
    let source = bindings
        .query_row(params![account, old], |r| r.get::<_, String>(0))
        .optional()?;
    let Some(source) = source else {
        if let Some(target) = native_match
            && let Some(source) = bindings
                .query_row(params![account, new], |r| r.get::<_, String>(0))
                .optional()?
        {
            return Ok(
                header_owner(db, account, &source, header, Some(outbox))?.as_deref()
                    == Some(target),
            );
        }
        return Ok(true);
    };
    let owner = header_owner(db, account, &source, header, native_match.map(|_| outbox))?;
    if owner.as_deref() != Some(native_match.unwrap_or(&new)) {
        return Ok(false);
    }
    for (index, table) in (0u32..).zip(TABLES) {
        if matches!(*table, "message_tags" | "message_reply_watches") {
            adopt_as(db, table, account, &source, &old, &new)?;
            db.prepare_cached(
                "DELETE FROM organization_unresolved
                 WHERE account_id=?1 AND mailbox_source_id=?2 AND header=?3 AND table_index=?4",
            )?
            .execute(params![account, source, header, index])?;
        }
    }
    Ok(true)
}

/// Retain unresolved rows and never overwrite an exact choice.
fn adopt(
    db: &Connection,
    table: &str,
    account: &str,
    source: &str,
    old: &str,
) -> Result<usize, AppError> {
    let Some(header) = old.strip_prefix("m:") else {
        return Ok(0);
    };
    let Some(new) = unique_header(db, account, source, header)? else {
        return Ok(0);
    };
    adopt_as(db, table, account, source, old, &new)
}

fn adopt_as(
    db: &Connection,
    table: &str,
    account: &str,
    source: &str,
    old: &str,
    new: &str,
) -> Result<usize, AppError> {
    let item = match table {
        "message_tags" => "'tag:'||message_tags.tag_id",
        "message_reply_watches" => "'watch'",
        "message_category_overrides" => "'category'",
        "message_archives" | "message_snoozes" | "message_set_aside" => "'inbox'",
        _ => "NULL",
    };
    let has_inbox_binding="SELECT EXISTS(
        SELECT 1 FROM message_archives WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3
        UNION ALL SELECT 1 FROM message_snoozes WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3
        UNION ALL SELECT 1 FROM message_set_aside WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3)";
    if item == "'inbox'"
        && db
            .prepare_cached(has_inbox_binding)?
            .query_row(params![account, source, new], |r| r.get::<_, bool>(0))?
    {
        return Ok(0);
    }
    let decision = format!("EXISTS(SELECT 1 FROM organization_decisions x
            WHERE x.account_id=?1 AND x.mailbox_source_id=?2 AND x.archive_key=?4 AND x.item={item})");
    let sql = format!(
        "UPDATE OR IGNORE {table} SET archive_key=?4
        WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND NOT {decision}"
    );
    let mut changed = db
        .prepare_cached(&sql)?
        .execute(params![account, source, old, new])?;
    // Rekeying is an UPDATE, so the INSERT triggers do not pin a position
    // whose number was already known but temporarily hidden or ambiguous.
    if changed > 0
        && let Some(id) = new.strip_prefix("i:")
    {
        db.prepare_cached(PIN_RECORD)?
            .execute(params![id, account, source])?;
    }
    // An explicit choice on this unique send postdates the legacy row. If
    // left under the header, it could replay onto the reconciled server key.
    if new.starts_with("o:") && matches!(table, "message_tags" | "message_reply_watches") {
        changed += db
            .prepare_cached(&format!(
                "DELETE FROM {table}
            WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND {decision}"
            ))?
            .execute(params![account, source, old, new])?;
    }
    Ok(changed)
}

pub(super) const REPAIR_RECORD: &str = "SELECT 'p:gmail_message_id:'||p.value FROM messages m JOIN accounts a ON a.id=m.account_id AND a.mailbox_source_id=m.mailbox_source_id
    JOIN message_provider_identities p ON p.message_id=m.id AND p.kind='gmail_message_id' AND p.conflicted=0
    AND p.account_id=m.account_id AND p.mailbox_source_id=m.mailbox_source_id
    WHERE m.id=?1 AND m.account_id=?2 AND m.mailbox_source_id=?3
    AND NOT EXISTS(SELECT 1 FROM organization_local WHERE message_id=m.id)";

impl Storage {
    /// Run from the cancellable background pass. A restart resumes the last
    /// committed tuple. No startup scan or network calls under the writer.
    pub(crate) fn repair_organization(
        &mut self,
        budget: std::time::Duration,
    ) -> Result<Option<CategoryBackfillStep>, AppError> {
        let started = std::time::Instant::now();
        // A key is indivisible. Leave headroom for the last key, saving the
        // cursor and committing the transaction before releasing the writer.
        let work_budget = budget / 2;
        let tx = self.db.transaction()?;
        let cursor = tx.query_row(
            "SELECT table_index,account_id,mailbox_source_id,archive_key FROM organization_repair WHERE id=1",[],
            |r|Ok((r.get::<_,u32>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))
        ).optional()?;
        let Some((mut index, mut account, mut source, mut key)) = cursor else {
            return Ok(None);
        };
        let mut accounts = BTreeSet::new();
        let mut updated = 0;
        while let Some(table) = TABLES
            .iter()
            .copied()
            .chain(["organization_decisions"])
            .nth(index as usize)
        {
            let rows = tx
                .prepare_cached(&format!(
                    "SELECT account_id,mailbox_source_id,archive_key FROM {table}
                WHERE (account_id,mailbox_source_id,archive_key)>(?1,?2,?3)
                ORDER BY account_id,mailbox_source_id,archive_key LIMIT 32"
                ))?
                .query_map(params![account, source, key], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if rows.is_empty() {
                index += 1;
                account.clear();
                source.clear();
                key.clear();
                continue;
            }
            for row in rows {
                (account, source, key) = row;
                let n = if let Some(id) = key.strip_prefix("i:") {
                    // A prior move may have adopted a number without preserving
                    // its record key. Probe the exact owner, never the header.
                    let numbered: Option<String> = tx
                        .prepare_cached(REPAIR_RECORD)?
                        .query_row(params![id, account, source], |r| r.get(0))
                        .optional()?;
                    if let Some(numbered) = numbered
                        && !has_decisions(&tx, &account, &source, &numbered)?
                    {
                        tx.prepare_cached("INSERT INTO organization_local VALUES(?1)")?
                            .execute([id])?
                    } else {
                        0
                    }
                } else if table == "organization_decisions" {
                    0
                } else {
                    adopt(&tx, table, &account, &source, &key)?
                };
                if let Some(header) = key.strip_prefix("m:")
                    && table != "organization_decisions"
                    && n == 0
                {
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO organization_unresolved VALUES(?1,?2,?3,?4)",
                    )?
                    .execute(params![account, source, header, index])?;
                }
                if n > 0 {
                    accounts.insert(account.clone());
                    updated += n;
                }
                // Finish at least one key, then persist only the last processed tuple.
                if started.elapsed() >= work_budget {
                    break;
                }
            }
            tx.execute("UPDATE organization_repair SET table_index=?1,account_id=?2,mailbox_source_id=?3,archive_key=?4 WHERE id=1",params![index,account,source,key])?;
            tx.commit()?;
            return Ok(Some(CategoryBackfillStep {
                finished: false,
                updated,
                rules_rekeyed: 0,
                account_ids: accounts.into_iter().collect(),
            }));
        }
        tx.execute("DELETE FROM organization_repair WHERE id=1", [])?;
        tx.commit()?;
        Ok(None)
    }
}

/// A stale undo must not recreate a binding for a different object or replay
/// an older state after the user repeated the same action.
pub(super) fn undo(
    db: &Connection,
    key: &super::archives::ArchiveKey,
    item: &str,
    version: i64,
    removed: bool,
) -> Result<(), AppError> {
    let current = db.prepare_cached("SELECT EXISTS(SELECT 1 FROM organization_decisions d
        WHERE d.account_id=?1 AND d.mailbox_source_id=?2 AND d.archive_key=?3 AND item=?4 AND version=?5)")?
        .query_row(params![key.account_id,key.source_id,key.key,item,version],|r|r.get::<_,bool>(0))?;
    if !current {
        return Err(AppError::new(crate::ErrorCode::Conflict));
    }
    decide(db, &key.account_id, &key.source_id, &key.key, item, removed)?;
    Ok(())
}

/// A unique reply header resolves only that delivery. A conversation can
/// include other independent messages sharing the header.
pub(super) fn reply_keys(
    db: &Connection,
    account: &str,
    headers: impl Iterator<Item = String>,
) -> Result<(String, BTreeSet<String>), AppError> {
    let source: String = db
        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id=?1")?
        .query_row([account], |r| r.get(0))?;
    let mut keys = BTreeSet::new();
    for header in headers.collect::<BTreeSet<_>>() {
        if let Some(owner) = unique_header(db, account, &source, &header)? {
            keys.insert(owner);
            // A reply can arrive before the repair cursor reaches the old
            // binding. Apply the same timestamp checks to both spellings.
            keys.insert(format!("m:{header}"));
        }
    }
    Ok((source, keys))
}

/// Legacy tag records carry only an account and a header. Both directions
/// must round trip. In particular two headers for one object are ambiguous.
pub(super) fn portable_header(
    db: &Connection,
    account: &str,
    source: &str,
    key: &str,
) -> Result<Option<String>, AppError> {
    if db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM organization_source_changes WHERE account_id=?1)",
        )?
        .query_row([account], |r| r.get::<_, bool>(0))?
    {
        return Ok(None);
    }
    let headers=db.prepare_cached("SELECT DISTINCT message_id_header FROM messages m
        WHERE m.account_id=?1 AND m.mailbox_source_id=?2 AND m.remote_state='present'
          AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.sync_link_state='linked' AND m.message_id_header<>''
          AND m.id IN (SELECT substr(?3,3) WHERE ?3 GLOB 'i:*'
              UNION ALL SELECT message_id FROM organization_objects WHERE account_id=?1
              AND mailbox_source_id=?2 AND kind='gmail_message_id' AND ?3 GLOB 'p:gmail_message_id:*' AND value=substr(?3,20))
          AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
          AND NOT EXISTS(SELECT 1 FROM message_provider_identities WHERE message_id=m.id AND conflicted=1)
        UNION SELECT trim(message_id,'<>') FROM outbox WHERE account_id=?1 AND ?3 GLOB 'o:*' AND id=substr(?3,3) LIMIT 2")?
        .query_map(params![account,source,key],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if let [header] = headers.as_slice()
        && unique_header(db, account, source, header)?.as_deref() == Some(key)
    {
        return Ok(Some(header.clone()));
    }
    Ok(None)
}

pub(super) fn portable_owner(
    db: &Connection,
    account: &str,
    source: &str,
    header: &str,
) -> Result<Option<String>, AppError> {
    if let Some(key) = unique_header(db, account, source, header)?
        && portable_header(db, account, source, &key)?.as_deref() == Some(header)
    {
        return Ok(Some(key));
    }
    Ok(None)
}

pub(super) fn verify(
    db: &Connection,
    account: &str,
    source: &str,
    key: &str,
    item: &str,
    expected: &str,
) -> Result<(), AppError> {
    let version = db
        .prepare_cached(
            "SELECT version FROM organization_decisions
        WHERE account_id=?1 AND mailbox_source_id=?2 AND archive_key=?3 AND item=?4",
        )?
        .query_row(params![account, source, key, item], |r| r.get::<_, i64>(0))
        .optional()?;
    if version.is_none_or(|v| v.to_string() != expected) {
        return Err(AppError::new(crate::ErrorCode::Conflict));
    }
    Ok(())
}

/// A late header or number may identify an owner after the first pass. Probe
/// the unresolved tuples once per batch and leave ambiguous rows untouched.
pub(super) fn recheck(db: &Connection, ids: &[&str]) -> Result<(), AppError> {
    if ids.is_empty()
        || !db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM organization_unresolved)")?
            .query_row([], |r| r.get::<_, bool>(0))?
    {
        return Ok(());
    }
    let sql = "SELECT DISTINCT x.account_id,x.mailbox_source_id,x.header,x.table_index
        FROM json_each(?1) j CROSS JOIN messages m ON m.id=j.value
        CROSS JOIN organization_unresolved x ON x.account_id=m.account_id
            AND x.mailbox_source_id=m.mailbox_source_id AND x.header=m.message_id_header";
    let rows = db
        .prepare_cached(sql)?
        .query_map([super::encode(&ids)?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u32>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (account, source, header, index) in rows {
        if let Some(table) = TABLES.get(index as usize)
            && adopt(db, table, &account, &source, &format!("m:{header}"))? > 0
        {
            db.prepare_cached(
                "DELETE FROM organization_unresolved
                WHERE account_id=?1 AND mailbox_source_id=?2 AND header=?3 AND table_index=?4",
            )?
            .execute(params![account, source, header, index])?;
        }
    }
    Ok(())
}
