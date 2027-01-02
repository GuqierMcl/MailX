//! One instance policy. An expiry check is independent of the authorization
//! that originally moved a copy into trash.
use super::{
    Proofs, conflict, now,
    risk::{DELETED, PRESENT},
    tag,
};
use crate::{
    AppError, MailxCore,
    storage::{Storage, decode, encode},
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupRetention {
    pub version: i64,
    pub days: u32,
    pub effective_at: String,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RetentionImpact {
    pub eligible: u32,
    pub deleted: u32,
    pub unknown: u32,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionPreview {
    pub id: String,
    pub version: i64,
    pub days: u32,
    pub expires_at: String,
    pub impact: RetentionImpact,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetentionChoice {
    pub version: i64,
    pub days: u32,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetentionConfirmation {
    pub id: String,
    pub version: i64,
    pub days: u32,
}

pub(super) fn settings(db: &Connection) -> Result<BackupRetention, AppError> {
    Ok(db
        .prepare_cached(
            "SELECT version,days,effective_at FROM mail_backup_retention WHERE singleton=1",
        )?
        .query_row([], |r| {
            Ok(BackupRetention {
                version: r.get(0)?,
                days: r.get(1)?,
                effective_at: r.get(2)?,
            })
        })?)
}

pub(super) fn cutoff(at: &str, days: u32) -> Result<String, AppError> {
    if !matches!(days, 7 | 30 | 90) {
        return Err(AppError::validation("days"));
    }
    Ok(at
        .parse::<DateTime<Utc>>()
        .map_err(|_| conflict())?
        .checked_sub_signed(Duration::days(days.into()))
        .ok_or_else(conflict)?
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}
fn impact(storage: &Storage, at: &str, days: u32) -> Result<RetentionImpact, AppError> {
    checked_impact(storage, at, days, &mut Proofs::default(), None)
}
fn checked_impact(
    storage: &Storage,
    at: &str,
    days: u32,
    proofs: &mut Proofs,
    prior: Option<&Proofs>,
) -> Result<RetentionImpact, AppError> {
    let mut result = RetentionImpact::default();
    if days == 0 {
        return Ok(result);
    }
    let mut stmt = storage.db.prepare_cached("SELECT id FROM mail_backup_copies WHERE trashed_at IS NOT NULL AND trashed_at<=?1 ORDER BY trashed_at,id")?;
    let mut rows = stmt.query([cutoff(at, days)?])?;
    let mut eligible = storage.db.prepare_cached(super::expiry::ELIGIBLE_COPY)?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, String>(0)?;
        match proofs.inspect(storage, &id, prior)?.risk {
            PRESENT if eligible.exists([&id])? => result.eligible += 1,
            DELETED => result.deleted += 1,
            _ => result.unknown += 1,
        }
    }
    Ok(result)
}

impl MailxCore {
    pub fn backup_retention(&self) -> Result<BackupRetention, AppError> {
        settings(&self.read_accounts()?.storage().db)
    }
    pub fn backup_expired_counts(&self) -> Result<RetentionImpact, AppError> {
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        impact(storage, &now(), settings(&storage.db)?.days)
    }
    pub fn preview_backup_retention(
        &self,
        session: &str,
        choice: RetentionChoice,
    ) -> Result<RetentionPreview, AppError> {
        let session = tag(session)?;
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        if settings(&storage.db)?.version != choice.version {
            return Err(conflict());
        }
        let preview = RetentionPreview {
            id: Uuid::new_v4().to_string(),
            version: choice.version,
            days: choice.days,
            expires_at: (Utc::now() + Duration::minutes(15))
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            impact: impact(storage, &now(), choice.days)?,
        };
        drop(reader);
        self.cleanup_write(|db| {
            db.execute("DELETE FROM mail_backup_retention_previews WHERE result IS NULL AND expires_at<=?1", [now()])?;
            db.execute(
                "INSERT INTO mail_backup_retention_previews(id,session_tag,expires_at,impact) VALUES(?1,?2,?3,?4)",
                params![preview.id, session, preview.expires_at, encode(&preview)?],
            )?;
            Ok(preview)
        })
    }
    pub fn confirm_backup_retention(
        &self,
        session: &str,
        request: RetentionConfirmation,
        grant: impl FnOnce(
            &dyn Fn() -> Result<BackupRetention, AppError>,
        ) -> Result<BackupRetention, AppError>,
    ) -> Result<BackupRetention, AppError> {
        let session = tag(session)?;
        let reader = self.read_accounts()?;
        let storage = reader.storage();
        let generation = super::revision(&storage.db)?;
        let (encoded, result) = storage
            .db
            .query_row("SELECT impact,result FROM mail_backup_retention_previews WHERE id=?1 AND session_tag=?2", params![request.id, session], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .optional()?
            .ok_or_else(conflict)?;
        let preview: RetentionPreview = decode(&encoded)?;
        if preview.version != request.version || preview.days != request.days {
            return Err(conflict());
        }
        if let Some(result) = result {
            return decode(&result);
        }
        let checked_at = now();
        let mut proofs = Proofs::default();
        if preview.expires_at <= checked_at
            || preview.impact
                != checked_impact(storage, &checked_at, request.days, &mut proofs, None)?
        {
            return Err(conflict());
        }
        storage.end_interrupted_transaction();
        let applied = grant(&|| {
            self.checked_cleanup_write(storage, generation, || {
                if preview.impact
                    != checked_impact(
                        storage,
                        &checked_at,
                        request.days,
                        &mut Proofs::default(),
                        Some(&proofs),
                    )?
                {
                    return Err(conflict());
                }
                Ok(())
            }, |db| {
                let stamp = now();
                if preview.expires_at <= stamp {
                    return Err(conflict());
                }
                // A large digest pass can cross an expiry boundary without a
                // single database write. Do not confirm a now-larger count.
                if request.days != 0
                    && db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM mail_backup_copies WHERE trashed_at>?1 AND trashed_at<=?2)",
                        params![
                            cutoff(&checked_at, request.days)?,
                            cutoff(&stamp, request.days)?
                        ],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    return Err(conflict());
                }
                let changed =
                    db.execute("UPDATE mail_backup_retention SET days=?1,version=version+1,effective_at=?2,
                    next_local_check='',local_time='',local_id='' WHERE singleton=1 AND version=?3", params![request.days, stamp, request.version])?;
                if changed != 1 {
                    return Err(conflict());
                }
                let next = settings(db)?;
                db.execute("UPDATE mail_backup_retention_previews SET result=?2 WHERE id=?1", params![request.id, encode(&next)?])?;
                Ok(next)
            })
        })?;
        self.backup_notify.notify_one();
        Ok(applied)
    }
}
