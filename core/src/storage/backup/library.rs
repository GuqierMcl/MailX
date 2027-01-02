//! Instance history has no dependency on a current mailbox or its index.
//! A source version protects access independently of the copy's content.
use super::save::Header;
use crate::{
    AppError, ErrorCode, MailxCore,
    storage::{decode, encode, search_index},
};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupCopyRef {
    pub collection_id: String,
    pub source_id: String,
    pub source_version: i64,
    pub copy_id: String,
    pub version: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSource {
    pub collection_id: String,
    pub source_id: String,
    pub source_version: i64,
    pub account_id: Option<String>,
    pub display_name: String,
    pub address: String,
    pub backend: String,
    pub detached_at: Option<String>,
    pub copies: u64,
    pub damaged: u32,
    pub historical: u32,
    pub removed: u32,
    pub trashed: u32,
    pub bytes: u64,
    pub last_saved_at: Option<String>,
    pub latest_run: Option<String>,
    pub folders: Vec<BackupPath>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPath {
    pub folder_id: String,
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupQuery {
    pub collection_id: String,
    pub source_id: String,
    pub source_version: i64,
    pub folder_id: Option<String>,
    pub text: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    #[serde(skip_serializing)]
    pub cursor: Option<BackupCursor>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupCursor {
    scope: String,
    received_at: String,
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupSummary {
    pub copy: BackupCopyRef,
    pub(crate) header: Header,
    pub received_at: String,
    pub date_known: bool,
    pub saved_at: String,
    pub size: u64,
    pub health: String,
    pub conflict: bool,
    pub historical_version: bool,
    pub indexed: bool,
    pub verified_at: Option<String>,
    pub folders: Vec<BackupPath>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupPage {
    pub items: Vec<BackupSummary>,
    pub next: Option<BackupCursor>,
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

impl BackupCopyRef {
    /// Check access before opening a file, then check again before delivery.
    pub(crate) fn authorize(&self, db: &Connection) -> Result<(), AppError> {
        if db.prepare_cached("SELECT EXISTS(SELECT 1 FROM mail_backup_copies c JOIN mail_backup_sources s ON c.source_id=s.id
            WHERE s.collection_id=?1 AND s.id=?2 AND s.version=?3 AND c.id=?4 AND c.version=?5 AND c.trashed_at IS NULL)")?
            .query_row(params![self.collection_id,self.source_id,self.source_version,self.copy_id,self.version],|r|r.get::<_,bool>(0))? {
            Ok(())
        } else { Err(missing()) }
    }
}

fn paths(db: &Connection, source: &str, copy: Option<&str>) -> Result<Vec<BackupPath>, AppError> {
    let (scope, value) = if let Some(id) = copy {
        ("m.copy_id=?1", id)
    } else {
        ("m.source_id=?1", source)
    };
    Ok(db.prepare_cached(&format!("SELECT DISTINCT m.folder_id,m.folder_path FROM mail_backup_memberships m
        JOIN mail_backup_copies c ON c.id=m.copy_id WHERE {scope} AND c.trashed_at IS NULL ORDER BY m.folder_path,m.folder_id"))?
        .query_map([value],|r|Ok(BackupPath{folder_id:r.get(0)?,path:r.get(1)?}))?.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn utc(date: &str) -> Result<String, AppError> {
    Ok(chrono::DateTime::parse_from_rfc3339(date)
        .map_err(|_| AppError::validation("date"))?
        .to_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Only filters whose evidence survives deletion belong here. Unsupported
/// workbench filters must suppress this separate read-only section.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackupSearch {
    pub profile_id: String,
    pub account_ids: Vec<String>,
    pub folder_ids: Vec<String>,
    pub text: String,
    pub since: Option<String>,
    pub until: Option<String>,
    #[serde(skip_serializing)]
    pub cursor: Option<BackupCursor>,
}

impl BackupQuery {
    fn selection(&self, db: &Connection) -> Result<(String, Vec<Value>, String), AppError> {
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM mail_backup_sources WHERE collection_id=?1 AND id=?2 AND version=?3)",
            params![self.collection_id,self.source_id,self.source_version],|r|r.get::<_,bool>(0))? {return Err(missing())}
        let scope = format!("{:x}", Sha256::digest(encode(self)?.as_bytes()));
        let mut sql =
            String::from(" FROM mail_backup_copies c WHERE c.source_id=? AND c.trashed_at IS NULL");
        let mut values = vec![Value::from(self.source_id.clone())];
        if let Some(f) = &self.folder_id {
            sql.push_str(" AND EXISTS(SELECT 1 FROM mail_backup_memberships m WHERE m.source_id=c.source_id AND m.folder_id=? AND m.copy_id=c.id)");
            values.push(f.clone().into());
        }
        if self.since.is_some() || self.until.is_some() {
            sql.push_str(" AND c.time_basis<>'unknown'");
        }
        if let Some(since) = &self.since {
            sql.push_str(" AND c.received_at>=?");
            values.push(utc(since)?.into());
        }
        if let Some(until) = &self.until {
            sql.push_str(" AND c.received_at<?");
            values.push(utc(until)?.into());
        }
        if let Some(terms) = search_index::parse_query(self.text.as_deref().unwrap_or_default())? {
            let (condition, args) = terms.backup_ids_subquery();
            sql.push_str(&format!(" AND c.id IN ({condition})"));
            values.extend(args);
        }
        if let Some(cursor) = &self.cursor {
            if cursor.scope != scope {
                return Err(AppError::validation("cursor"));
            }
            sql.push_str(" AND (c.received_at,c.id)<(?,?)");
            values.push(cursor.received_at.clone().into());
            values.push(cursor.id.clone().into());
        }
        sql.push_str(" ORDER BY c.received_at DESC,c.id DESC");
        Ok((sql, values, scope))
    }
    fn key(&self, id: String, version: i64) -> BackupCopyRef {
        BackupCopyRef {
            collection_id: self.collection_id.clone(),
            source_id: self.source_id.clone(),
            source_version: self.source_version,
            copy_id: id,
            version,
        }
    }
}

impl MailxCore {
    // Advance over at most one page, even when all of it is already indexed.
    // The cursor belongs to the instance, so a restart can revisit a partial
    // batch without holding a database transaction during MIME processing.
    pub(crate) fn step_backup_index(
        &self,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<bool, AppError> {
        // One resumable pass per instance. An idle slot or a settings wake
        // must not restart a scan of the entire retained library.
        let Ok(mut finished) = self.backup_index_done.try_lock() else {
            return Ok(false);
        };
        if *finished {
            return Ok(false);
        }
        const PAGE: usize = 50;
        let page = {
            let reader = self.read_accounts()?;
            let db = &reader.storage().db;
            let mut stmt=db.prepare_cached("SELECT c.id,s.collection_id,c.version,
                c.trashed_at IS NULL AND c.health IN ('healthy','unverified') AND (c.render_version<>?1 OR
                NOT EXISTS(SELECT 1 FROM mail_backup_search_docs d WHERE d.copy_id=c.id AND d.version=?2))
                FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id
                WHERE c.id>(SELECT last_id FROM mail_backup_index_cursor WHERE singleton=1) ORDER BY c.id LIMIT ?3")?;
            stmt.query_map(
                params![
                    crate::mail::render::SANITIZER_VERSION,
                    search_index::INDEX_VERSION,
                    PAGE as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, collection, version, stale) in &page {
            if *stop.borrow() {
                return Ok(false);
            }
            if *stale
                && let Err(e) = self.read_backup_copy(collection, id, *version)
                && !matches!(
                    e.code,
                    ErrorCode::NotFound
                        | ErrorCode::Conflict
                        | ErrorCode::StorageCorrupt
                        | ErrorCode::StorageUnavailable
                )
            {
                return Err(e);
            }
        }
        let more = page.len() == PAGE;
        let last = page
            .last()
            .filter(|_| more)
            .map(|r| r.0.as_str())
            .unwrap_or_default();
        self.accounts()?.storage().db.execute(
            "UPDATE mail_backup_index_cursor SET last_id=?1 WHERE singleton=1 AND last_id<>?1",
            [last],
        )?;
        *finished = !more;
        Ok(more)
    }

    pub fn mail_backup_sources(&self) -> Result<Vec<BackupSource>, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let mut stmt=db.prepare_cached("SELECT s.collection_id,s.id,s.version,CASE WHEN s.detached_at IS NULL THEN s.account_id END,
            s.display_name,s.address,s.backend,s.detached_at,count(c.id),coalesce(sum(c.raw_size),0),max(c.saved_at),
            (SELECT id FROM mail_backup_runs WHERE source_id=s.id ORDER BY created_at DESC,id DESC LIMIT 1),
            count(*) FILTER(WHERE c.health<>'healthy' OR c.conflict_key IS NOT NULL),
            count(*) FILTER(WHERE c.is_current=0),
            count(*) FILTER(WHERE c.id IS NOT NULL AND (s.detached_at IS NOT NULL OR
                (EXISTS(SELECT 1 FROM mail_backup_links l WHERE l.copy_id=c.id) AND NOT EXISTS(
                    SELECT 1 FROM mail_backup_links l JOIN messages m ON m.id=l.message_id WHERE l.copy_id=c.id AND m.remote_state<>'deleted')))),
            (SELECT count(*) FROM mail_backup_copies WHERE source_id=s.id AND trashed_at IS NOT NULL)
            FROM mail_backup_sources s LEFT JOIN mail_backup_copies c ON c.source_id=s.id AND c.trashed_at IS NULL
            GROUP BY s.id ORDER BY s.attached_at DESC,s.id")?;
        let mut rows = stmt.query([])?;
        let mut sources = Vec::new();
        while let Some(r) = rows.next()? {
            let source_id: String = r.get(1)?;
            sources.push(BackupSource {
                folders: paths(db, &source_id, None)?,
                collection_id: r.get(0)?,
                source_id,
                source_version: r.get(2)?,
                account_id: r.get(3)?,
                display_name: r.get(4)?,
                address: r.get(5)?,
                backend: r.get(6)?,
                detached_at: r.get(7)?,
                copies: r.get::<_, u32>(8)?.into(),
                bytes: u64::try_from(r.get::<_, i64>(9)?)
                    .map_err(|_| AppError::new(ErrorCode::StorageCorrupt))?,
                last_saved_at: r.get(10)?,
                latest_run: r.get(11)?,
                damaged: r.get(12)?,
                historical: r.get(13)?,
                removed: r.get(14)?,
                trashed: r.get(15)?,
            });
        }
        Ok(sources)
    }

    pub fn mail_backup_library(&self, query: BackupQuery) -> Result<BackupPage, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let (filter, args, scope) = query.selection(db)?;
        Self::backup_page(db, filter, args, scope)
    }

    /// Every linked position must have a confirmed tombstone. A missing
    /// account, unknown position or stale version is not proof of deletion.
    pub fn search_removed_mail(&self, query: BackupSearch) -> Result<BackupPage, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        if !reader.storage().managed_mail_storage
            || query.account_ids.is_empty()
            || query.folder_ids.is_empty()
        {
            return Err(AppError::validation("scope"));
        }
        let terms =
            search_index::parse_query(&query.text)?.ok_or_else(|| AppError::validation("text"))?;
        let epoch: i64 = db.query_row(
            "SELECT version FROM mail_backup_search_epoch WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        let scope = format!("{:x}", Sha256::digest(encode(&(&query, epoch))?.as_bytes()));
        let index_version = search_index::INDEX_VERSION;
        let (matches, params) = terms.backup_ids_subquery();
        let mut filter=format!(" FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id
            JOIN accounts a ON a.id=s.account_id AND a.mailbox_source_id=s.mailbox_source_id
            WHERE c.trashed_at IS NULL AND s.detached_at IS NULL AND c.is_current=1 AND c.health='healthy' AND c.conflict_key IS NULL
            AND EXISTS(SELECT 1 FROM mail_backup_search_docs doc WHERE doc.copy_id=c.id AND doc.version={index_version})
            AND s.account_id IN (SELECT value FROM json_each(?)) AND c.id IN ({matches})
            AND EXISTS(SELECT 1 FROM mail_backup_memberships h JOIN folders f ON f.id=h.folder_id
                JOIN mail_backup_links l ON l.message_id=h.original_id AND l.copy_id=h.copy_id
                WHERE h.copy_id=c.id AND f.account_id=s.account_id AND f.mailbox_source_id=s.mailbox_source_id
                AND f.selectable=1 AND f.move_retention=0 AND h.folder_id IN (SELECT value FROM json_each(?)))
            AND NOT EXISTS(SELECT 1 FROM mail_backup_deliveries d LEFT JOIN mail_backup_links l ON l.copy_id=d.copy_id AND l.message_id=d.original_id
                LEFT JOIN messages m ON m.id=l.message_id LEFT JOIN message_versions v ON v.message_id=m.id
                WHERE d.copy_id=c.id AND (m.id IS NULL OR m.remote_state<>'deleted' OR m.account_id<>s.account_id OR m.mailbox_source_id<>s.mailbox_source_id
                OR l.position_version<>coalesce(v.position_version,0) OR l.content_version<>coalesce(v.content_version,0)
                OR EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id) OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=m.id) OR EXISTS(SELECT 1 FROM message_deletions WHERE message_id=m.id)
                OR EXISTS(SELECT 1 FROM sender_rules sr WHERE sr.address=lower(m.from_address) AND sr.is_blocked=1)))
            AND NOT EXISTS(SELECT 1 FROM mail_backup_links l JOIN messages m ON m.id=l.message_id WHERE l.copy_id=c.id AND m.remote_state<>'deleted')");
        let mut args = vec![Value::from(encode(&query.account_ids)?)];
        args.extend(params);
        args.push(encode(&query.folder_ids)?.into());
        for (date, comparison) in [(query.since, ">="), (query.until, "<")] {
            if let Some(value) = date {
                filter.push_str(&format!(
                    " AND c.time_basis<>'unknown' AND c.received_at{comparison}?"
                ));
                args.push(utc(&value)?.into());
            }
        }
        if let Some(cursor) = query.cursor {
            if cursor.scope != scope {
                return Err(AppError::validation("cursor"));
            }
            filter.push_str(" AND (c.received_at,c.id)<(?,?)");
            args.push(cursor.received_at.into());
            args.push(cursor.id.into());
        }
        filter.push_str(" ORDER BY c.received_at DESC,c.id DESC");
        Self::backup_page(db, filter, args, scope)
    }

    fn backup_page(
        db: &Connection,
        filter: String,
        args: Vec<Value>,
        scope: String,
    ) -> Result<BackupPage, AppError> {
        const PAGE: usize = 50;
        let version = search_index::INDEX_VERSION;
        let mut stmt=db.prepare_cached(&format!("SELECT c.id,c.version,c.header_json,c.received_at,c.saved_at,c.raw_size,c.health,
            c.conflict_key IS NOT NULL,c.is_current=0,EXISTS(SELECT 1 FROM mail_backup_search_docs WHERE copy_id=c.id AND version={version}),
            c.verified_at,c.source_id,(SELECT collection_id FROM mail_backup_sources WHERE id=c.source_id),
            (SELECT version FROM mail_backup_sources WHERE id=c.source_id),c.time_basis<>'unknown' AS date_known {filter} LIMIT {}",PAGE+1))?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut items = Vec::new();
        while let Some(r) = rows.next()? {
            let copy = BackupCopyRef {
                copy_id: r.get(0)?,
                version: r.get(1)?,
                source_id: r.get(11)?,
                collection_id: r.get(12)?,
                source_version: r.get(13)?,
            };
            items.push(BackupSummary {
                folders: paths(db, &copy.source_id, Some(&copy.copy_id))?,
                copy,
                header: decode(&r.get::<_, String>(2)?)?,
                received_at: r.get(3)?,
                date_known: r.get("date_known")?,
                saved_at: r.get(4)?,
                size: r.get::<_, u32>(5)?.into(),
                health: r.get(6)?,
                conflict: r.get(7)?,
                historical_version: r.get(8)?,
                indexed: r.get(9)?,
                verified_at: r.get(10)?,
            });
        }
        let next = if items.len() > PAGE {
            items.pop();
            items.last().map(|last| BackupCursor {
                scope,
                received_at: last.received_at.clone(),
                id: last.copy.copy_id.clone(),
            })
        } else {
            None
        };
        Ok(BackupPage { items, next })
    }

    /// Freeze only the identifiers and versions. The stream never holds a
    /// database snapshot or the content of a whole folder while writing.
    pub fn mail_backup_export_selection(
        &self,
        query: BackupQuery,
    ) -> Result<Vec<BackupCopyRef>, AppError> {
        if query.folder_id.is_none() || query.cursor.is_some() {
            return Err(AppError::validation("folderId"));
        }
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        let (filter, args, _) = query.selection(db)?;
        Ok(db
            .prepare(&format!("SELECT c.id,c.version {filter}"))?
            .query_map(params_from_iter(args), |r| {
                Ok(query.key(r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn check_mail_backup_access(&self, key: &BackupCopyRef) -> Result<(), AppError> {
        key.authorize(&self.read_accounts()?.storage().db)
    }

    pub fn mail_backup_eml(&self, key: &BackupCopyRef) -> Result<Vec<u8>, AppError> {
        self.check_mail_backup_access(key)?;
        let (raw, _, _) = self.read_backup_bytes(&key.collection_id, &key.copy_id, key.version)?;
        self.check_mail_backup_access(key)?;
        Ok(raw)
    }

    pub(crate) fn backup_header(&self, key: &BackupCopyRef) -> Result<Header, AppError> {
        let reader = self.read_accounts()?;
        let db = &reader.storage().db;
        key.authorize(db)?;
        let raw = db
            .query_row(
                "SELECT header_json FROM mail_backup_copies WHERE id=?1",
                [&key.copy_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(missing)?;
        decode(&raw)
    }
}
