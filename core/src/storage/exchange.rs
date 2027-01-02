//! Content observations supplement, but never replace, the provider version.
use super::messages::SyncTarget;
use crate::AppError;
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub(crate) struct Observation<'a> {
    pub received_at: Option<chrono::DateTime<chrono::Utc>>,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub subject: Option<&'a str>,
    pub header: Option<String>,
    pub preview: Option<&'a str>,
    pub size: Option<u32>,
    pub attachments: Option<bool>,
}

#[derive(Default, PartialEq)]
struct Evidence {
    subject: Option<Vec<u8>>,
    header: Option<Vec<u8>>,
    preview: Option<Vec<u8>>,
    size: Option<u32>,
    attachments: Option<bool>,
}

fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

pub(super) const PREVIOUS: &str = "SELECT subject,header,preview,size,attachments
    FROM exchange_observations WHERE folder_id=?1 AND uid=?2";

// Older databases lack the provider snapshot. Use only directly comparable
// fields on the exact delivery. A rendered preview can differ from the server.
pub(super) const LEGACY: &str = "SELECT subject,message_id_header,size,has_attachment FROM messages
    WHERE folder_id=?1 AND uid_validity=1 AND uid=?2 AND account_id=?3 AND mailbox_source_id=?4";

fn contradicts<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    matches!((a,b),(Some(a),Some(b)) if a!=b)
}

impl Observation<'_> {
    // Cached items skip header insertion. Only add stronger date evidence
    // for this exact delivery. Never replace the list's sort timestamp.
    pub(super) fn remember_date(
        &self,
        tx: &Transaction<'_>,
        target: &SyncTarget,
        uid: u32,
    ) -> Result<bool, AppError> {
        if self.received_at.is_none() && self.sent_at.is_none() {
            return Ok(false);
        }
        let format = |d: chrono::DateTime<chrono::Utc>| {
            d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let mut statement = tx.prepare_cached(
            "INSERT INTO message_original_dates(message_id,original_at,basis)
             SELECT m.id, CASE WHEN f.role='sent' THEN coalesce(?5,?4) ELSE coalesce(?4,?5) END,
                    CASE WHEN ?4 IS NULL OR (f.role='sent' AND ?5 IS NOT NULL) THEN 'sent' ELSE 'received' END
             FROM messages m JOIN folders f ON f.id=m.folder_id
             WHERE m.folder_id=?1 AND m.uid_validity=?2 AND m.uid=?3 AND m.account_id=?6
                AND m.mailbox_source_id=?7 AND m.remote_state='present'
                AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=m.id)
                AND NOT EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=m.id)
                AND NOT EXISTS(SELECT 1 FROM message_versions v WHERE v.message_id=m.id AND v.position_version>0
                    AND EXISTS(SELECT 1 FROM message_original_dates d WHERE d.message_id=m.id))
             ON CONFLICT(message_id) DO UPDATE SET original_at=excluded.original_at,basis=excluded.basis
             WHERE basis='header' OR (basis<>excluded.basis AND excluded.basis=CASE WHEN
                (SELECT role FROM folders WHERE id=?1)='sent' THEN 'sent' ELSE 'received' END)
             RETURNING message_id,original_at,basis")?;
        let changed = statement
            .query_row(
                params![
                    target.folder_id,
                    target.uid_validity,
                    uid,
                    self.received_at.map(format),
                    self.sent_at.map(format),
                    target.account_id,
                    target.mailbox_source_id
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, date, basis)) = changed {
            super::backup::revise_date(tx, &id, &date, &basis)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(super) fn save(
        &self,
        tx: &Transaction<'_>,
        target: &SyncTarget,
        uid: u32,
        existing: bool,
        key_changed: bool,
    ) -> Result<bool, AppError> {
        let prior = tx
            .prepare_cached(PREVIOUS)?
            .query_row(params![target.folder_id, uid], |r| {
                Ok(Evidence {
                    subject: r.get(0)?,
                    header: r.get(1)?,
                    preview: r.get(2)?,
                    size: r.get(3)?,
                    attachments: r.get(4)?,
                })
            })
            .optional()?;
        let recorded = prior.is_some();
        let old = if !recorded && existing && !key_changed {
            tx.prepare_cached(LEGACY)?
                .query_row(
                    params![
                        target.folder_id,
                        uid,
                        target.account_id,
                        target.mailbox_source_id
                    ],
                    |r| {
                        Ok(Evidence {
                            subject: r
                                .get::<_, Option<String>>(0)?
                                .as_deref()
                                .filter(|v| !v.is_empty())
                                .map(digest),
                            header: r.get::<_, Option<String>>(1)?.as_deref().map(digest),
                            preview: None,
                            size: r.get::<_, Option<u32>>(2)?.filter(|n| *n > 0),
                            attachments: r.get(3)?,
                        })
                    },
                )
                .optional()?
                .unwrap_or_default()
        } else {
            prior.unwrap_or_default()
        };
        let next = Evidence {
            subject: self.subject.map(digest).or_else(|| old.subject.clone()),
            header: self
                .header
                .as_deref()
                .map(digest)
                .or_else(|| old.header.clone()),
            preview: self.preview.map(digest).or_else(|| old.preview.clone()),
            size: self.size.or(old.size),
            attachments: self.attachments.or(old.attachments),
        };
        let conflict = contradicts(&old.subject, &next.subject)
            || contradicts(&old.header, &next.header)
            || contradicts(&old.preview, &next.preview)
            || contradicts(&old.size, &next.size)
            || contradicts(&old.attachments, &next.attachments);
        if !recorded || old != next {
            tx.prepare_cached("INSERT OR REPLACE INTO exchange_observations(folder_id,uid,subject,header,preview,size,attachments)
                VALUES(?1,?2,?3,?4,?5,?6,?7)")?.execute(params![target.folder_id,uid,next.subject,next.header,next.preview,next.size,next.attachments])?;
        }
        if conflict && !key_changed {
            // Key changes already invalidate both paths through the mapping triggers.
            tx.prepare_cached("INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
                SELECT id,0 FROM messages WHERE folder_id=?1 AND uid_validity=1 AND uid=?2 AND account_id=?3 AND mailbox_source_id=?4
                AND sync_link_state='linked' AND body_retention<>'authoritative'")?
                .execute(params![target.folder_id,uid,target.account_id,target.mailbox_source_id])?;
            tx.prepare_cached("UPDATE move_content_evidence SET revision=revision+1 WHERE message_id IN (
                SELECT message_id FROM message_move_resolutions WHERE folder_id=?1 AND uid_validity=1 AND uid=?2 AND account_id=?3 AND mailbox_source_id=?4)")?
                .execute(params![target.folder_id,uid,target.account_id,target.mailbox_source_id])?;
        }
        if key_changed || conflict {
            tx.prepare_cached("UPDATE messages SET subject=coalesce(?5,subject),size=coalesce(?6,size),has_attachment=coalesce(?7,has_attachment)
                WHERE folder_id=?1 AND uid_validity=1 AND uid=?2 AND account_id=?3 AND mailbox_source_id=?4 AND sync_link_state='linked' AND body_retention<>'authoritative'")?
                .execute(params![target.folder_id,uid,target.account_id,target.mailbox_source_id,self.subject,self.size,self.attachments])?;
        }
        Ok(conflict)
    }
}
