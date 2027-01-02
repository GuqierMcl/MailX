//! Independent copy publication. The caller owns the work-item transaction,
//! including the final claim check and result. No networking or parsing inside.
use super::{BackupBinding, Storage, identity};
use crate::{
    AppError, ErrorCode,
    mail::{
        MailAddress,
        render::{self, MAX_MESSAGE_BYTES, RenderedPart, SANITIZER_VERSION},
    },
    storage::{
        bodies::{self, BlobStore, BodyIdentity, StoredBlob},
        encode,
        messages::SyncTarget,
        originals,
        search_index::{self, index_text, truncate_utf8},
    },
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Header {
    pub subject: String,
    pub from: MailAddress,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
    pub sent_at: Option<String>,
    pub message_id: Option<String>,
    pub preview: String,
    pub encrypted: bool,
}

pub(super) struct Document {
    header: String,
    sent_at: Option<String>,
    fields: [String; 5],
    parts: Vec<RenderedPart>,
    parsed: bool,
}

impl Document {
    pub(super) fn repair(raw: &[u8], id: &str) -> Option<Self> {
        Self::prepare(raw, id).ok().filter(|d| d.parsed)
    }

    // The caller owns the transaction and has checked the frozen copy version.
    pub(super) fn reindex(&self, db: &Connection, id: &str) -> Result<(), AppError> {
        self.index(db, id)?;
        db.execute(
            "UPDATE mail_backup_copies SET header_json=?2,health=?3,render_version=?4 WHERE id=?1",
            params![id, self.header, self.health(), SANITIZER_VERSION],
        )?;
        Ok(())
    }

    fn prepare(raw: &[u8], id: &str) -> Result<Self, AppError> {
        let record = crate::sync::headers::parse_file_header(raw, chrono::Utc::now());
        let encrypted = crate::openpgp::message::find_encrypted(raw).is_some();
        // Only the outer MIME is ever passed to this renderer. A deferred
        // placeholder is not an attachment, even when it has a plausible size.
        let rendered = crate::sync::bodies::render_stored_catching_panic(raw, id, false)
            .ok()
            .filter(|r| {
                !r.parts
                    .iter()
                    .any(|p| p.size == 0 && render::is_deferred_attachment_stub(raw, p.part_index))
            });
        let parsed = rendered.is_some();
        let text = rendered
            .as_ref()
            .filter(|_| !encrypted)
            .and_then(|r| r.plain_text.as_deref())
            .unwrap_or_default();
        let header = Header {
            subject: record.subject,
            from: MailAddress {
                name: record.from_name,
                address: record.from_address,
            },
            to: record.to_addresses,
            cc: record.cc_addresses,
            reply_to: record.reply_to_addresses,
            sent_at: record.sent_at,
            message_id: record.message_id_header,
            preview: render::preview(Some(text)),
            encrypted,
        };
        let people = std::iter::once(&header.from)
            .chain(&header.to)
            .chain(&header.cc)
            .flat_map(|a| [a.name.as_deref().unwrap_or_default(), &a.address])
            .collect::<Vec<_>>()
            .join(" ");
        let body = index_text(truncate_utf8(text, search_index::BODY_LIMIT));
        let parts = rendered.map(|r| r.parts).unwrap_or_default();
        let attachments = parts
            .iter()
            .filter_map(|p| p.filename.as_deref())
            .collect::<Vec<_>>()
            .join(" ");
        let fields = [
            index_text(&header.subject),
            index_text(&people),
            index_text(&header.preview),
            body,
            index_text(&attachments),
        ];
        Ok(Self {
            header: encode(&header)?,
            sent_at: header.sent_at,
            fields,
            parts,
            parsed,
        })
    }

    fn health(&self) -> &'static str {
        if self.parsed { "healthy" } else { "unverified" }
    }

    fn index(&self, db: &Connection, id: &str) -> Result<(), AppError> {
        db.execute("DELETE FROM mail_backup_parts WHERE copy_id=?1", [id])?;
        db.execute("DELETE FROM mail_backup_search_docs WHERE copy_id=?1", [id])?;
        let mut stmt=db.prepare_cached("INSERT INTO mail_backup_parts(copy_id,part_index,content_id,filename,mime_type,size,is_inline)
            VALUES(?1,?2,?3,?4,?5,?6,?7)")?;
        for part in &self.parts {
            stmt.execute(params![
                id,
                part.part_index as i64,
                part.content_id,
                part.filename,
                part.mime_type,
                i64::try_from(part.size).map_err(|_| AppError::new(ErrorCode::StorageCorrupt))?,
                part.is_inline
            ])?;
        }
        let rowid: i64 = db.query_row(
            "INSERT INTO mail_backup_search_docs(copy_id,version) VALUES(?1,?2) RETURNING rowid",
            params![id, search_index::INDEX_VERSION],
            |r| r.get(0),
        )?;
        let [subject, people, preview, body, attachments] = &self.fields;
        db.execute("INSERT INTO mail_backup_search_fts(rowid,subject,people,preview,body,attachments) VALUES(?1,?2,?3,?4,?5,?6)",
            params![rowid,subject,people,preview,body,attachments])?;
        Ok(())
    }
}

pub(crate) struct Prepared {
    original: BodyIdentity,
    binding: BackupBinding,
    historical: bool,
    blob: StoredBlob,
    basis: String,
    received_at: String,
    candidate: String,
    document: Document,
}

#[derive(Debug)]
pub(crate) struct ResultCopy {
    pub id: String,
    pub complete: bool,
}

fn conflict() -> AppError {
    AppError::new(ErrorCode::Conflict)
}

pub(super) fn check_source(
    db: &Connection,
    original: &BodyIdentity,
    binding: &BackupBinding,
) -> Result<(), AppError> {
    check_position(db, original, binding, false)
}

fn check_position(
    db: &Connection,
    original: &BodyIdentity,
    binding: &BackupBinding,
    independent: bool,
) -> Result<(), AppError> {
    if !bodies::current(db, original)? {
        return Err(conflict());
    }
    let profile = Storage::account_backend_in(db, &original.account_id)?;
    let Some(pending) = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=?7)
         FROM mail_backup_sources s
         JOIN accounts a ON a.id=s.account_id AND a.mailbox_source_id=s.mailbox_source_id
         JOIN folders f ON f.id=?6 AND f.account_id=a.id AND f.mailbox_source_id=a.mailbox_source_id
         WHERE s.id=?1 AND s.collection_id=?2 AND s.account_id=?3 AND s.mailbox_source_id=?4
           AND s.version=?5 AND s.detached_at IS NULL AND f.origin='remote' AND f.selectable=1
           AND f.move_retention=0 AND s.backend=?8
           AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=?7)
           AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?7)
           AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=?7)",
            params![
                binding.source_id,
                binding.collection_id,
                original.account_id,
                original.mailbox_source_id,
                binding.version,
                original.folder_id,
                original.message_id,
                profile.backend.as_db_str()
            ],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
    else {
        return Err(conflict());
    };
    // A change of Exchange mapping invalidates every local byte. A3 can
    // still fetch the current item and remove the marker on a verified commit.
    // A malformed download may be independently held for this exact
    // version. Never unlock the previous version's ordinary cache for it.
    if pending && !independent {
        return Err(AppError::new(ErrorCode::BodyNotCached));
    }
    if profile.backend == crate::accounts::backend::MailBackend::Pop3
        && Storage::pop3_inbox_in(db, &original.account_id, &original.mailbox_source_id)?.as_ref()
            != Some(&original.folder_id)
    {
        return Err(conflict());
    }
    Ok(())
}

// A shared read can finish before the backup waiter. A parse error must
// not publish a cache entry, but a valid job may still keep the exact EML.
pub(in crate::storage) const PARSE_OWNERS: &str = concat!("SELECT i.id AS owner,s.id AS source FROM mail_backup_items i
    JOIN mail_backup_runs r ON r.id=i.run_id JOIN mail_backup_sources s ON s.id=r.source_id
    WHERE i.current_id=?1 AND i.state IN ('working','queued','waiting') AND r.state IN ('running','registering')
      AND s.account_id=?2 AND s.mailbox_source_id=?3 AND s.detached_at IS NULL AND s.version=r.binding_version
      AND coalesce(i.current_position,i.position_version)=?4 AND i.content_version=?5
      AND coalesce(i.current_content,i.content_version)=?5
      AND ",active_selection!(),"
      AND NOT EXISTS(SELECT 1 FROM mail_backup_blocked WHERE id=i.id)
      AND NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts WHERE message_id=?1 AND content_version=?5)
      AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=?1)
      AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1)
      AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=?1)");

impl Storage {
    pub(crate) fn wants_unparsed(&self, m: &BodyIdentity) -> Result<bool, AppError> {
        Ok(self.db.prepare_cached(PARSE_OWNERS)?.exists(params![
            m.message_id,
            m.account_id,
            m.mailbox_source_id,
            m.position_version,
            m.content_version
        ])?)
    }

    pub(crate) fn hold_unparsed(
        &mut self,
        m: &BodyIdentity,
        blob: &StoredBlob,
    ) -> Result<(), AppError> {
        let tx = self.db.transaction()?;
        self.blobs.require_live(blob)?;
        tx.prepare_cached(&format!("INSERT INTO mail_backup_blob_holds(owner_kind,owner_id,source_id,raw_sha256,raw_size,disputed)
            SELECT 'item',owner,source,?6,?7,0 FROM ({PARSE_OWNERS}) WHERE true
            ON CONFLICT(owner_kind,owner_id) DO NOTHING"))?.execute(params![m.message_id,m.account_id,m.mailbox_source_id,m.position_version,m.content_version,blob.sha256,blob.size as i64])?;
        tx.commit()?;
        Ok(())
    }

    /// Called on a reader snapshot after A3 has completed, even on a cache hit.
    pub(crate) fn prepare_backup(
        &self,
        original: BodyIdentity,
        binding: BackupBinding,
        held: Option<StoredBlob>,
    ) -> Result<Prepared, AppError> {
        check_position(&self.db, &original, &binding, held.is_some())?;
        // A sibling's content identifier is weaker evidence than this
        // delivery's own complete original, including after a verified move.
        let blob = match held {
            Some(blob) => blob,
            None => {
                self.original_plan(&original)?
                    .local
                    .ok_or_else(|| AppError::new(ErrorCode::BodyNotCached))?
                    .raw
            }
        };
        let (mut received_at,mut basis):(String,String) = self.db.query_row(
            "SELECT coalesce(d.original_at,m.received_at),coalesce(d.basis,'unknown') FROM messages m
             LEFT JOIN message_original_dates d ON d.message_id=m.id WHERE m.id=?1",
            [&original.message_id],
            |r| Ok((r.get(0)?,r.get(1)?)),
        )?;
        let candidate = Uuid::new_v4().to_string();
        let raw = self.blobs.read_durable(&blob)?;
        let document = Document::prepare(&raw, &candidate)?;
        if basis == "unknown"
            && let Some(date) = &document.sent_at
        {
            received_at = date.clone();
            basis = "header".into();
        }
        Ok(Prepared {
            original,
            binding,
            blob,
            historical: false,
            basis,
            received_at,
            candidate,
            document,
        })
    }
}

impl Prepared {
    /// Validate borrowed as well as directly owned originals. A successful
    /// download outcome alone cannot stand in for a current file reference.
    pub(crate) fn publish(
        &self,
        tx: &Transaction<'_>,
        files: &BlobStore,
        held: Option<&StoredBlob>,
    ) -> Result<ResultCopy, AppError> {
        let m = &self.original;
        check_position(
            tx,
            m,
            &self.binding,
            held.is_some() && !self.document.parsed,
        )?;
        let current = originals::plans(tx, &m.account_id, &m.mailbox_source_id, &[&m.message_id])?
            .remove(&m.message_id)
            .and_then(|plan| plan.local);
        if let Some(owned) = held {
            if &self.blob != owned {
                return Err(conflict());
            }
            if let Some(supplier) = current
                && &supplier.raw != owned
            {
                originals::isolate_in(tx, &m.message_id, &m.account_id, &m.mailbox_source_id)?;
                if supplier.position.id == m.message_id {
                    // Same coordinate, different full bytes. Keep the held
                    // history without attaching it to the replacement.
                    let history = self.store(tx, files, m, owned, false)?;
                    return disputed(tx, history.id);
                }
            }
        } else {
            let supplier = current
                .filter(|live| live.raw == self.blob)
                .ok_or_else(conflict)?;
            // A content identifier can suggest a donor before the first
            // independent read. The receipt can veto that loan as well.
            if supplier.position.id!=m.message_id && tx.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM mail_backup_move_originals WHERE survivor_id=?1 AND source_id=?2
                 AND content_version=?3 AND (raw_sha256,raw_size)<>(?4,?5))"
            )?.query_row(params![m.message_id,self.binding.source_id,m.content_version,self.blob.sha256,self.blob.size as i64],|r|r.get::<_,bool>(0))? {
                return Err(conflict());
            }
        }
        self.store(tx, files, m, &self.blob, true)
    }

    fn store(
        &self,
        tx: &Transaction<'_>,
        files: &BlobStore,
        m: &BodyIdentity,
        blob: &StoredBlob,
        live: bool,
    ) -> Result<ResultCopy, AppError> {
        let s = &self.binding.source_id;
        files.require_live(blob)?;
        let size = i64::try_from(blob.size).map_err(|_| conflict())?;
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        super::movement::claim_target(tx, s, &m.message_id, m.content_version, &blob.sha256, size)?;
        // Revalidation may change a mapping's epoch without changing bytes.
        // Reserve the new epoch on the same delivery only after verifying both.
        let previous = tx
            .query_row(
                "SELECT c.id,c.raw_sha256=?4 AND c.raw_size=?5,c.is_current
             FROM mail_backup_deliveries d JOIN mail_backup_copies c ON c.id=d.copy_id
             WHERE d.source_id=?1 AND d.original_id=?2 AND d.content_version<=?3
             AND c.trashed_at IS NULL AND (d.content_version=?3 OR (c.is_current=1 AND c.raw_sha256=?4 AND c.raw_size=?5))
             ORDER BY d.content_version DESC LIMIT 1",
                params![s, m.message_id, m.content_version, blob.sha256, size],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?;
        // A late result for an older epoch cannot supersede a newer version.
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM mail_backup_deliveries WHERE source_id=?1 AND original_id=?2 AND content_version>?3)",params![s,m.message_id,m.content_version],|r|r.get::<_,bool>(0))? { return Err(conflict()) }
        let id = match previous {
            Some((id, true, true)) => {
                let refreshed = tx.execute(
                    "UPDATE mail_backup_copies SET health=?2,verified_at=?3,render_version=?4,header_json=?5,version=version+1
                    WHERE id=?1 AND (health<>?2 OR render_version<>?4 OR NOT EXISTS(
                        SELECT 1 FROM mail_backup_search_docs WHERE copy_id=?1 AND version=?6))",
                    params![id,self.document.health(),now,SANITIZER_VERSION,self.document.header,search_index::INDEX_VERSION])?;
                if refreshed > 0 {
                    self.document.index(tx, &id)?;
                }
                id
            }
            Some((id, false, _)) => return disputed(tx, id),
            Some((_, true, false)) => return Err(conflict()),
            None => {
                // A verified new version supersedes only this delivery. Keep
                // earlier bytes and original paths searchable as history.
                tx.execute(
                    "UPDATE mail_backup_copies SET is_current=0,version=version+1
                     WHERE id IN (SELECT copy_id FROM mail_backup_deliveries
                        WHERE source_id=?1 AND original_id=?2 AND content_version<?3)
                       AND is_current=1 AND trashed_at IS NULL AND NOT EXISTS(
                        SELECT 1 FROM mail_backup_links l WHERE l.copy_id=mail_backup_copies.id AND l.message_id<>?2)",
                    params![s,m.message_id,m.content_version],
                )?;
                tx.execute("INSERT INTO mail_backup_copies(id,source_id,original_id,content_version,raw_sha256,raw_size,
                    header_json,received_at,time_basis,saved_at,health,verified_at,render_version)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?12,?9,?10,?9,?11)",params![self.candidate,s,m.message_id,m.content_version,
                    blob.sha256,size,self.document.header,self.received_at,now,self.document.health(),SANITIZER_VERSION,self.basis])?;
                self.document.index(tx, &self.candidate)?;
                self.candidate.clone()
            }
        };
        tx.execute("INSERT INTO mail_backup_memberships(copy_id,source_id,original_id,folder_id,folder_path,generation,uid,position_version,content_version)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(copy_id,original_id,folder_id,generation,uid,content_version) DO NOTHING",
            params![id,s,m.message_id,m.folder_id,m.remote_name,m.uid_validity,m.uid,m.position_version,m.content_version])?;
        if live {
            if self.basis == "header" {
                tx.execute(
                    "INSERT INTO message_original_dates(message_id,original_at,basis)
                VALUES(?1,?2,'header') ON CONFLICT DO NOTHING",
                    params![m.message_id, self.received_at],
                )?;
            }
            tx.execute("INSERT INTO mail_backup_links(message_id,source_id,copy_id,position_version,content_version)
            VALUES(?1,?2,?3,?4,?5) ON CONFLICT(message_id) DO UPDATE SET copy_id=excluded.copy_id,
            position_version=excluded.position_version,content_version=excluded.content_version WHERE source_id=excluded.source_id",
            params![m.message_id,s,id,m.position_version,m.content_version])?;
            let target = SyncTarget {
                account_id: m.account_id.clone(),
                mailbox_source_id: m.mailbox_source_id.clone(),
                folder_id: m.folder_id.clone(),
                uid_validity: m.uid_validity,
            };
            if id != self.candidate {
                super::refresh_copy_date(tx, &id)?;
            }
            identity::observe(tx, &target, &m.message_id)?;
        }
        // Reconciliation can change the winning id or revoke a disputed link.
        Ok(tx.query_row("SELECT c.id,c.health='healthy' AND c.conflict_key IS NULL AND c.is_current=1 FROM mail_backup_deliveries d
            JOIN mail_backup_copies c ON c.id=d.copy_id WHERE d.source_id=?1 AND d.original_id=?2 AND d.content_version=?3",
            params![s,m.message_id,m.content_version],|r|Ok(ResultCopy{id:r.get(0)?,complete:r.get(1)?}))?)
    }
}

pub(super) fn disputed(db: &Connection, id: String) -> Result<ResultCopy, AppError> {
    db.execute("UPDATE mail_backup_copies SET conflict_key=coalesce(object_key,id),object_key=NULL,version=version+1
        WHERE id=?1 AND conflict_key IS NULL",[&id])?;
    db.execute("DELETE FROM mail_backup_links WHERE copy_id=?1", [&id])?;
    Ok(ResultCopy {
        id,
        complete: false,
    })
}

/// A versioned read of the independent library. No account or network fallback.
pub(crate) struct CheckedCopy {
    #[cfg(test)]
    pub raw: Vec<u8>,
    pub version: i64,
    pub complete: bool,
}

impl crate::MailxCore {
    pub(super) fn read_backup_bytes(
        &self,
        collection: &str,
        id: &str,
        version: i64,
    ) -> Result<(Vec<u8>, StoredBlob, BlobStore), AppError> {
        let (blob, files) = {
            let reader = self.read_accounts()?;
            let storage = reader.storage();
            let blob = storage
                .db
                .query_row(
                    "SELECT c.raw_sha256,c.raw_size FROM mail_backup_copies c
                JOIN mail_backup_sources s ON s.id=c.source_id WHERE c.id=?1 AND s.collection_id=?2
                AND c.version=?3 AND c.trashed_at IS NULL",
                    params![id, collection, version],
                    |r| {
                        Ok(StoredBlob {
                            sha256: r.get(0)?,
                            size: u64::from(r.get::<_, u32>(1)?),
                        })
                    },
                )
                .optional()?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            (blob, storage.blobs.clone())
        };
        if blob.size > MAX_MESSAGE_BYTES as u64 {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let raw = match files.read_for_reuse(&blob) {
            Ok(Some(raw)) => raw,
            result => {
                let (health, error) = match result {
                    Ok(None) => {
                        let missing = std::fs::symlink_metadata(
                            files.root_path().join(&blob.sha256[..2]).join(&blob.sha256),
                        )
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                        (
                            if missing { "missing" } else { "corrupt" },
                            AppError::new(ErrorCode::StorageCorrupt),
                        )
                    }
                    Err(e) => ("unavailable", e),
                    _ => unreachable!(),
                };
                super::reading::withdraw(
                    &self.accounts()?.storage().db,
                    &blob,
                    id,
                    version,
                    health,
                )?;
                return Err(error);
            }
        };
        Ok((raw, blob, files))
    }

    pub(crate) fn read_backup_copy(
        &self,
        collection: &str,
        id: &str,
        version: i64,
    ) -> Result<CheckedCopy, AppError> {
        let (raw, blob, files) = self.read_backup_bytes(collection, id, version)?;
        let document = Document::prepare(&raw, id)?;
        let mut service = self.accounts()?;
        let storage = service.storage_mut();
        let tx = storage.db.transaction()?;
        let current = tx
            .query_row(
                "SELECT c.health=?4 AND c.render_version=?5 AND EXISTS(
                SELECT 1 FROM mail_backup_search_docs WHERE copy_id=c.id AND version=?6)
            FROM mail_backup_copies c JOIN mail_backup_sources s ON s.id=c.source_id
            WHERE c.id=?1 AND s.collection_id=?2 AND c.version=?3 AND c.trashed_at IS NULL
            AND c.raw_sha256=?7 AND c.raw_size=?8",
                params![
                    id,
                    collection,
                    version,
                    document.health(),
                    SANITIZER_VERSION,
                    search_index::INDEX_VERSION,
                    blob.sha256,
                    blob.size as i64
                ],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .ok_or_else(conflict)?;
        if !current {
            files.require_live(&blob)?;
            document.reindex(&tx, id)?;
            tx.execute(
                "UPDATE mail_backup_copies SET version=version+1,verified_at=?2 WHERE id=?1",
                params![id, chrono::Utc::now().to_rfc3339()],
            )?;
        }
        if document.parsed && !current {
            super::reading::restore_verified(&tx, &blob, &super::policy::now())?;
        }
        tx.commit()?;
        Ok(CheckedCopy {
            #[cfg(test)]
            raw,
            version: version + i64::from(!current),
            complete: document.parsed,
        })
    }
}

pub(super) struct Hold {
    pub blob: StoredBlob,
    pub disputed: bool,
}

impl super::runs::Claim {
    fn check_held(&self, db: &Connection) -> Result<(), AppError> {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1)
            OR EXISTS(SELECT 1 FROM message_moves WHERE message_id=?1)
            OR EXISTS(SELECT 1 FROM message_deletions WHERE message_id=?1)
            OR EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=?1)",
            [&self.current],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(conflict());
        }
        Ok(())
    }
    fn held(&self, db: &Connection) -> Result<Option<Hold>, AppError> {
        Ok(db
            .prepare_cached(
                "SELECT h.raw_sha256,h.raw_size,coalesce(h.disputed,NOT EXISTS(
                SELECT 1 FROM mail_backup_items i JOIN message_bodies b ON b.message_id=i.current_id
                WHERE i.id=h.owner_id AND b.is_partial=0 AND b.raw_sha256=h.raw_sha256 AND b.raw_size=h.raw_size))
             FROM mail_backup_blob_holds h WHERE h.owner_kind='item' AND h.owner_id=?1 AND h.source_id=?2",
            )?
            .query_row(params![self.id, self.binding.source_id], |r| {
                Ok(Hold {
                    blob: StoredBlob {
                        sha256: r.get(0)?,
                        size: r.get::<_, u32>(1)?.into(),
                    },
                    disputed: r.get(2)?,
                })
            })
            .optional()?)
    }

    // The task owns this original independently of the reading cache. A1
    // replaces the current position and revokes the lease on landing. An
    // Exchange content change always needs its own verified bytes.
    pub(super) fn current_hold(
        &self,
        db: &Connection,
        m: &BodyIdentity,
    ) -> Result<Option<Hold>, AppError> {
        if m.message_id != self.current || !self.matches(m) || self.frozen_content != self.content {
            return Ok(None);
        }
        self.held(db)
    }

    pub(crate) fn prepare(&self, storage: &Storage) -> Result<Prepared, AppError> {
        if !self.valid(&storage.db)? {
            return Err(conflict());
        }
        let live = bodies::read_identity(&storage.db, &self.current)?;
        // When two absorbed positions disagree, publish each held original
        // under its frozen id. Sharing the surviving id would discard one.
        if let Some(original) = live.as_ref().filter(|m| self.matches(m))
            && let held = self.current_hold(&storage.db, original)?
            && !(self.current != self.original && held.as_ref().is_some_and(|h| h.disputed))
        {
            let held = held.map(|h| h.blob);
            let mut prepared =
                storage.prepare_backup(original.clone(), self.binding.clone(), held)?;
            if let Some(time) = &self.time {
                prepared.received_at = time.clone();
                prepared.basis = self.basis.clone().unwrap_or_else(|| "unknown".into());
            }
            return Ok(prepared);
        }
        let Some(Hold { blob, .. }) = self.held(&storage.db)? else {
            return Err(if live.is_none() {
                AppError::new(ErrorCode::NotFound)
            } else {
                AppError::new(ErrorCode::BodyNotCached)
            });
        };
        self.check_held(&storage.db)?;
        let candidate = Uuid::new_v4().to_string();
        let raw = storage.blobs.read_durable(&blob)?;
        let document = Document::prepare(&raw, &candidate)?;
        let original = BodyIdentity {
            message_id: self.original.clone(),
            account_id: self.account.clone(),
            mailbox_source_id: self.mailbox.clone(),
            account_revision: 0,
            position_version: self.frozen_position,
            content_version: self.frozen_content,
            folder_id: self.folder.clone(),
            remote_name: self.path.clone(),
            uid_validity: self.generation,
            uid: self.uid,
            size: Some(blob.size),
            has_attachment: !document.parts.is_empty(),
        };
        Ok(Prepared {
            original,
            binding: self.binding.clone(),
            historical: true,
            blob,
            received_at: self
                .time
                .clone()
                .or_else(|| document.sent_at.clone())
                .unwrap_or_default(),
            basis: self.basis.clone().unwrap_or_else(|| {
                if document.sent_at.is_some() {
                    "header".into()
                } else {
                    "unknown".into()
                }
            }),
            candidate,
            document,
        })
    }

    // Deletion after a confirmed move may leave only the item's hold.
    // The lease binds the landing. Never attach historical bytes to a
    // different position, mapping or content epoch.
    fn publish_held(
        &self,
        tx: &Transaction<'_>,
        files: &BlobStore,
        prepared: &Prepared,
    ) -> Result<ResultCopy, AppError> {
        self.check_held(tx)?;
        let m = &prepared.original;
        let hold = self.held(tx)?.ok_or_else(conflict)?;
        let frozen = m.message_id == self.original && m.position_version == self.frozen_position;
        let landed = m.message_id == self.current && self.matches(m);
        if !(frozen || landed)
            || m.content_version != self.frozen_content
            || hold.blob != prepared.blob
        {
            return Err(conflict());
        }
        let target = if hold.disputed {
            super::movement::disputed_target(tx, &self.id, m, &prepared.blob)?
        } else {
            // The live receipt may have been released with the folder.
            // Only this exact owner can reuse its verified target history.
            super::movement::claim_held_target(
                tx,
                &self.id,
                &self.binding.source_id,
                m,
                &prepared.blob,
            )?;
            None
        };
        let result = prepared.store(
            tx,
            files,
            target.as_ref().unwrap_or(m),
            &prepared.blob,
            false,
        )?;
        if hold.disputed {
            disputed(tx, result.id)
        } else {
            Ok(result)
        }
    }

    pub(crate) fn commit(&self, storage: &mut Storage, prepared: Prepared) -> Result<(), AppError> {
        crate::storage::with_durable_synchronous_mut(&mut storage.db, |db| {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if !self.valid(&tx)? || self.binding != prepared.binding {
                return Err(conflict());
            }
            if self.wait_for_position(&tx)? {
                tx.commit()?;
                return Ok(());
            }
            let m = &prepared.original;
            let held = self.current_hold(&tx, m)?;
            if held
                .as_ref()
                .is_some_and(|owned| owned.blob != prepared.blob)
            {
                // The original arrived during a borrowed read. Reclaim it
                // without dropping the hold or counting a failed attempt.
                tx.execute(
                    "UPDATE mail_backup_items SET state='queued',lease=lease+1 WHERE id=?1",
                    [&self.id],
                )?;
                tx.commit()?;
                return Ok(());
            }
            let result = if prepared.historical
                || held.as_ref().is_some_and(|h| h.disputed)
                || !bodies::current(&tx, m)?
            {
                self.publish_held(&tx, &storage.blobs, &prepared)?
            } else {
                prepared.publish(&tx, &storage.blobs, held.as_ref().map(|h| &h.blob))?
            };
            if result.complete {
                self.saved(&tx, &result.id, prepared.original.content_version)?;
                if result.id == prepared.candidate {
                    tx.execute("UPDATE mail_backup_receipts SET added=1 WHERE run_id=(SELECT run_id FROM mail_backup_items WHERE id=?1) AND copy_id=?2",params![self.id,result.id])?;
                }
            } else {
                // A prior run may already have saved the same bytes at
                // the landing. A conflict with *different* bytes must
                // never receive this item's frozen source path.
                if tx.query_row(
                    "SELECT raw_sha256=?3 AND raw_size=?4 AND EXISTS(
                        SELECT 1 FROM mail_backup_memberships WHERE copy_id=?1 AND original_id=?5 AND content_version=?6)
                     FROM mail_backup_copies WHERE id=?1 AND source_id=?2",
                    params![
                        result.id,
                        self.binding.source_id,
                        prepared.blob.sha256,
                        i64::try_from(prepared.blob.size).map_err(|_| conflict())?,
                        m.message_id, m.content_version
                    ],
                    |r| r.get::<_, bool>(0),
                )? {
                    self.preserve_path(&tx, &result.id, m.content_version)?;
                }
                self.settle(
                    &tx,
                    "failed",
                    Some(if prepared.document.parsed {
                        "conflict"
                    } else {
                        "parse"
                    }),
                    Some(&result.id),
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}
