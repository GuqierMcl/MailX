//! Authorize the original first. The copy supplies bytes only. MIME ids,
//! actions and privacy preferences continue to belong to the original.
use crate::{
    AppError, ErrorCode,
    mail::{
        AttachmentSummary, EmailBody,
        render::{self, SANITIZER_VERSION},
    },
    storage::{
        Storage,
        bodies::{CachedBody, StoredBlob},
    },
};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LinkedCopy {
    pub(crate) blob: StoredBlob,
    id: String,
    version: i64,
    binding: i64,
}

impl Storage {
    pub(crate) fn linked_copy(&self, message: &str) -> Result<Option<LinkedCopy>, AppError> {
        if !self.managed_mail_storage {
            return Ok(None);
        }
        Ok(self.db.prepare_cached("SELECT copy_id,version,binding_version,raw_sha256,raw_size FROM mail_backup_readable WHERE message_id=?1")?
            .query_row([message],|r|Ok(LinkedCopy{id:r.get(0)?,version:r.get(1)?,binding:r.get(2)?,blob:StoredBlob{sha256:r.get(3)?,size:r.get::<_,u32>(4)?.into()}})).optional()?)
    }

    /// Writer-side cache checks (including A3 publication) must never treat a
    /// backup as the source cache or parse a file under the service mutex.
    pub(crate) fn reading_copy(&self, message: &str) -> Result<Option<LinkedCopy>, AppError> {
        if !self.is_read_only() {
            return Ok(None);
        }
        self.linked_copy(message)
    }
    pub(in crate::storage) fn linked_body(
        &self,
        message: &str,
    ) -> Result<Option<CachedBody>, AppError> {
        let Some(copy) = self.reading_copy(message)? else {
            return Ok(None);
        };
        let raw = self
            .blobs
            .read_for_reuse(&copy.blob)?
            .ok_or_else(|| AppError::new(ErrorCode::StorageCorrupt))?;
        let rendered = render::render_stored(&raw, message, false)
            .map_err(|_| AppError::new(ErrorCode::BodyNotCached))?;
        Ok(Some(CachedBody {
            raw: copy.blob,
            rendered,
            sanitizer_version: SANITIZER_VERSION,
            authoritative: false,
            is_partial: false,
        }))
    }
}

pub(in crate::storage) fn detail(
    id: &str,
    body: CachedBody,
) -> (EmailBody, Vec<AttachmentSummary>, Option<String>) {
    let r = body.rendered;
    let attachments = r
        .parts
        .into_iter()
        .map(|p| AttachmentSummary {
            id: format!("{id}:{}", p.part_index),
            filename: p
                .filename
                .map(|f| crate::mail::filename::repair_attachment_name(&f, &p.mime_type))
                .unwrap_or_default(),
            mime_type: p.mime_type,
            size: p.size,
            is_inline: p.is_inline,
        })
        .collect();
    (
        EmailBody {
            text: r.plain_text,
            has_html: r.sanitized_html.is_some(),
            truncated: r.truncated,
            remote_images_blocked: r.remote_images_blocked,
        },
        attachments,
        r.list_unsubscribe,
    )
}

impl LinkedCopy {
    pub(crate) fn withdraw(&self, db: &Connection, health: &str) -> Result<(), AppError> {
        withdraw(db, &self.blob, &self.id, self.version, health)
    }
}

/// Keep the expected digest and reference for exact repair. Do not discard a
/// pinned or locally owned original because a file became unavailable.
pub(super) fn withdraw(
    db: &Connection,
    blob: &StoredBlob,
    id: &str,
    version: i64,
    health: &str,
) -> Result<(), AppError> {
    let tx = db.unchecked_transaction()?;
    let changed=tx.execute("UPDATE mail_backup_copies SET health=?2,version=version+1
        WHERE raw_sha256=?1 AND trashed_at IS NULL AND health<>'unverified' AND health<>?2 AND (?2<>'unavailable' OR health='healthy')
        AND EXISTS(SELECT 1 FROM mail_backup_copies WHERE id=?3 AND version=?4 AND raw_sha256=?1 AND trashed_at IS NULL)",
        params![blob.sha256,health,id,version])?;
    if changed > 0 {
        // A shared file can disappear temporarily. Invalidate old observations,
        // but keep the frozen trash membership version intact. Both recovery
        // and expiry independently verify the bytes before consuming it.
        tx.execute(
            "UPDATE mail_backup_trash_links SET invalidated_at=?2 WHERE copy_id IN
             (SELECT id FROM mail_backup_copies WHERE raw_sha256=?1 AND trashed_at IS NOT NULL)",
            params![blob.sha256, super::policy::now()],
        )?;
        tx.execute(
            "DELETE FROM mail_backup_expiry_evidence WHERE copy_id IN
             (SELECT id FROM mail_backup_copies WHERE raw_sha256=?1 AND trashed_at IS NOT NULL)",
            [&blob.sha256],
        )?;
    }
    if changed > 0 && matches!(health, "missing" | "corrupt") {
        tx.execute("INSERT OR IGNORE INTO mail_backup_damaged_caches SELECT b.message_id,b.raw_sha256,coalesce(v.content_version,0)
            FROM message_bodies b JOIN messages m ON m.id=b.message_id LEFT JOIN message_versions v ON v.message_id=b.message_id
            WHERE b.raw_sha256=?1 AND m.body_state='ready'",[&blob.sha256])?;
        tx.execute("UPDATE messages SET body_state=CASE WHEN body_retention='authoritative' THEN 'failed' ELSE 'missing' END,
           body_failure=CASE WHEN body_retention='authoritative' THEN 'corrupt' ELSE NULL END
           WHERE body_state='ready' AND id IN(SELECT message_id FROM message_bodies WHERE raw_sha256=?1)",[&blob.sha256])?;
        tx.execute(
            "UPDATE search_docs SET has_body=0 WHERE email_id IN
            (SELECT message_id FROM mail_backup_damaged_caches WHERE raw_sha256=?1)",
            [&blob.sha256],
        )?;
    }
    tx.commit()?;
    Ok(())
}
/// Only a complete, synchronized blob, parsed successfully and still
/// referenced by the same digest and size, can restore the old documents.
pub(in crate::storage) fn restore_verified(
    db: &Connection,
    blob: &StoredBlob,
    now: &str,
) -> Result<(), AppError> {
    let changed=db.prepare_cached("UPDATE mail_backup_copies SET health='healthy',version=version+1,verified_at=?3
        WHERE raw_sha256=?1 AND raw_size=?2 AND trashed_at IS NULL AND health IN ('missing','corrupt','unavailable')
        AND render_version=?4 AND EXISTS(SELECT 1 FROM mail_backup_search_docs WHERE copy_id=mail_backup_copies.id AND version=?5)")?
        .execute(params![blob.sha256,blob.size as i64,now,SANITIZER_VERSION,crate::storage::search_index::INDEX_VERSION])?;
    if changed == 0
        && !db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM mail_backup_damaged_caches WHERE raw_sha256=?1)",
            )?
            .query_row([&blob.sha256], |r| r.get::<_, bool>(0))?
    {
        return Ok(());
    }
    db.execute("UPDATE messages SET body_state='ready',body_failure=NULL WHERE (body_state='missing' OR (body_state='failed' AND body_failure='corrupt'))
        AND id IN (SELECT d.message_id FROM mail_backup_damaged_caches d JOIN message_bodies b USING(message_id) LEFT JOIN message_versions v USING(message_id)
        WHERE d.raw_sha256=?1 AND b.raw_sha256=d.raw_sha256 AND b.raw_size=?2 AND d.content_version=coalesce(v.content_version,0)
        AND NOT EXISTS(SELECT 1 FROM message_content_pending p WHERE p.message_id=d.message_id))",params![blob.sha256,blob.size as i64])?;
    db.execute(
        "UPDATE search_docs SET has_body=1 WHERE email_id IN
        (SELECT d.message_id FROM mail_backup_damaged_caches d JOIN messages m ON m.id=d.message_id
          WHERE d.raw_sha256=?1 AND m.body_state='ready')",
        [&blob.sha256],
    )?;
    db.execute(
        "DELETE FROM mail_backup_damaged_caches WHERE raw_sha256=?1",
        [&blob.sha256],
    )?;
    Ok(())
}
