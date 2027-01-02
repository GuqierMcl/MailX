//! Server scheduling decisions are local and persistent. Only the body
//! manager may start network I/O or retry a single provider request.
use super::{
    increment,
    policy::now,
    runs::{Claim, PAGE, conflict},
};
use crate::{AppError, MailxCore};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::Duration;

fn after(time: DateTime<Utc>, delay: Duration) -> String {
    time.checked_add_signed(chrono::TimeDelta::from_std(delay).unwrap_or(chrono::TimeDelta::MAX))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 => 60,
        1 => 300,
        2 => 1800,
        _ => 3600,
    })
}

pub(crate) fn record_limit(
    db: &Connection,
    account: &str,
    mailbox: &str,
    delay: Duration,
) -> Result<(), AppError> {
    db.execute("INSERT INTO mail_backup_limits(account_id,mailbox_source_id,retry_at,reason)
        VALUES(?1,?2,?3,'rateLimited') ON CONFLICT DO UPDATE SET retry_at=max(retry_at,excluded.retry_at),reason=excluded.reason",
        params![account,mailbox,after(Utc::now(),delay)])?;
    Ok(())
}

pub(crate) fn limit(
    db: &Connection,
    account: &str,
    mailbox: &str,
) -> Result<Option<String>, AppError> {
    Ok(db.prepare_cached("SELECT retry_at FROM mail_backup_limits WHERE account_id=?1 AND mailbox_source_id=?2 AND retry_at>?3 AND reason='rateLimited'")?
        .query_row(params![account,mailbox,now()],|r|r.get(0)).optional()?)
}

pub(crate) fn blocked(
    db: &Connection,
    account: &str,
    mailbox: &str,
) -> Result<Option<(String, String)>, AppError> {
    Ok(db.prepare_cached("SELECT retry_at,CASE reason WHEN 'backgroundLimit' THEN 'rateLimited' ELSE reason END FROM mail_backup_limits WHERE account_id=?1 AND mailbox_source_id=?2
        AND retry_at>?3 ORDER BY retry_at DESC LIMIT 1")?.query_row(params![account,mailbox,now()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
}

pub(crate) fn writes_paused(db: &Connection) -> Result<bool, AppError> {
    Ok(db
        .prepare_cached("SELECT write_retry_at>?1 FROM mail_backup_scheduler WHERE singleton=1")?
        .query_row([now()], |r| r.get(0))?)
}

// Caller holds the service lock. A late refusal must not undo the
// credential-change trigger or affect another mailbox on this account.
pub(crate) fn current_connection(
    db: &Connection,
    account: &str,
    mailbox: &str,
    revision: u32,
) -> Result<bool, AppError> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1 AND mailbox_source_id=?2 AND revision=?3)", params![account,mailbox,revision], |row|row.get(0))?)
}

pub(crate) fn record_window_failure(
    db: &Connection,
    account: &str,
    source: &str,
    code: crate::mail::BodyFailureCode,
    revision: Option<u32>,
) -> Result<(), AppError> {
    use crate::mail::BodyFailureCode;
    let (until, reason) = if code == BodyFailureCode::Authentication {
        let Some(revision) = revision else {
            return Ok(());
        };
        if !current_connection(db, account, source, revision)? {
            return Ok(());
        }
        ("9999-12-31T23:59:59.999Z".into(), "authentication")
    } else {
        let retry_at = chrono::Utc::now() + chrono::Duration::minutes(1);
        let due = retry_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        if code == BodyFailureCode::Storage {
            db.execute("UPDATE mail_backup_scheduler SET write_retry_at=max(write_retry_at,?1) WHERE singleton=1",[due])?;
            return Ok(());
        }
        (due, code.as_db_str())
    };
    db.execute(
                        "INSERT INTO mail_backup_limits(account_id,mailbox_source_id,retry_at,reason)
                         SELECT id,mailbox_source_id,?3,?4 FROM accounts WHERE id=?1 AND mailbox_source_id=?2
                         ON CONFLICT DO UPDATE SET retry_at=max(retry_at,excluded.retry_at)",
                        params![account, source, until, reason],
                    )?;
    Ok(())
}

impl Claim {
    // A pending write-back is reversible. Keep its hold and do not turn a
    // temporary conflict into an unretryable result for this position.
    pub(crate) fn wait_for_position(&self, db: &Connection) -> Result<bool, AppError> {
        let pending = db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=?1)
             OR EXISTS(SELECT 1 FROM message_moves WHERE message_id=?1)
             OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE message_id=?1)",
            )?
            .query_row([&self.current], |r| r.get::<_, bool>(0))?;
        if pending {
            db.prepare_cached(
                "UPDATE mail_backup_items SET state='waiting',reason='pendingPosition',due_at=?3
                 WHERE id=?1 AND state='working' AND lease=?2",
            )?
            .execute(params![
                self.id,
                self.lease,
                after(Utc::now(), Duration::from_secs(15))
            ])?;
        }
        // Recheck at claim and publication. Older workers could requeue a
        // failed item without its disputed hold, or pin a replacement.
        if !pending
            && db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x
             WHERE x.message_id=?1 AND x.source_id=?2 AND x.content_version=?3
               AND NOT EXISTS(SELECT 1 FROM mail_backup_blob_holds h WHERE h.owner_kind='item'
                   AND h.owner_id=?4 AND h.source_id=x.source_id AND h.disputed=1))",
                )?
                .query_row(
                    params![self.current, self.binding.source_id, self.content, self.id],
                    |r| r.get::<_, bool>(0),
                )?
        {
            self.settle(db, "failed", Some("conflict"), None)?;
            return Ok(true);
        }
        Ok(pending)
    }

    pub(crate) fn defer(
        &self,
        db: &Connection,
        reason: &str,
        at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.defer_inner(db, reason, None, at)
    }

    pub(crate) fn defer_download(
        &self,
        db: &Connection,
        reason: &str,
        revision: u32,
        at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        self.defer_inner(db, reason, Some(revision), at)
    }

    fn defer_inner(
        &self,
        db: &Connection,
        reason: &str,
        revision: Option<u32>,
        at: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let tx = db.unchecked_transaction()?;
        if !self.valid(&tx)? {
            return Ok(());
        }
        if reason == "authentication"
            && let Some(revision) = revision
            && !current_connection(&tx, &self.account, &self.mailbox, revision)?
        {
            // Keep the attempt budget intact. Selection, pause and provider
            // limits are enforced as usual before the next network request.
            tx.execute(
                "UPDATE mail_backup_items SET state='queued',reason=NULL,due_at='',lease=lease+1
                WHERE id=?1 AND state='working' AND lease=?2",
                params![self.id, self.lease],
            )?;
            tx.commit()?;
            return Ok(());
        }
        let mut due = after(at, backoff(self.attempt));
        let mut reason = reason;
        if reason == "storage" {
            tx.execute("UPDATE mail_backup_scheduler SET write_retry_at=max(write_retry_at,?1) WHERE singleton=1",[&due])?;
        } else if reason != "fileUnavailable"
            && let Some(until) = limit(&tx, &self.account, &self.mailbox)?
        {
            reason = "rateLimited";
            due = due.max(until);
            // Persist the business deadline separately. Foreground reads
            // observe the provider deadline only, even after a restart.
            tx.execute("INSERT INTO mail_backup_limits(account_id,mailbox_source_id,retry_at,reason) VALUES(?1,?2,?3,'backgroundLimit')
                ON CONFLICT DO UPDATE SET retry_at=max(retry_at,excluded.retry_at)",params![self.account,self.mailbox,due])?;
        } else if matches!(reason, "network" | "providerPolicy")
            || (reason == "authentication" && revision.is_some())
        {
            if reason == "authentication" {
                due = "9999-12-31T23:59:59.999Z".into();
            }
            tx.execute("INSERT INTO mail_backup_limits(account_id,mailbox_source_id,retry_at,reason) VALUES(?1,?2,?3,?4)
                ON CONFLICT DO UPDATE SET retry_at=max(retry_at,excluded.retry_at)",params![self.account,self.mailbox,due,reason])?;
        }
        tx.execute(
            "UPDATE mail_backup_items SET state='waiting',reason=?3,due_at=?4,attempt=attempt+1
            WHERE id=?1 AND state='working' AND lease=?2",
            params![self.id, self.lease, reason, due],
        )?;
        tx.execute("UPDATE mail_backup_runs SET version=version+1 WHERE id=(SELECT run_id FROM mail_backup_items WHERE id=?1)", [&self.id])?;
        tx.commit()?;
        Ok(())
    }

    /// Check only at the network boundary. Same-source local reads, holds and
    /// complete cached files can still be verified while the provider rests.
    pub(crate) fn wait_if_limited(&self, db: &Connection) -> Result<bool, AppError> {
        if !self.valid(db)? {
            return Ok(true);
        }
        let Some((until, reason)) = blocked(db, &self.account, &self.mailbox)? else {
            return Ok(false);
        };
        db.execute(
            "UPDATE mail_backup_items SET state='waiting',reason=?4,due_at=?3
            WHERE id=?1 AND state='working' AND lease=?2",
            params![self.id, self.lease, until, reason],
        )?;
        Ok(true)
    }

    pub(crate) fn yield_to_reader(&self, db: &Connection) -> Result<(), AppError> {
        db.execute(
            "UPDATE mail_backup_items SET state='waiting',reason='foreground',due_at=?3
            WHERE id=?1 AND state='working' AND lease=?2",
            params![
                self.id,
                self.lease,
                after(Utc::now(), Duration::from_secs(1))
            ],
        )?;
        Ok(())
    }
}

pub(super) fn release_due(db: &Connection, at: &str) -> Result<(), AppError> {
    db.prepare_cached("UPDATE mail_backup_items SET state='queued',reason=NULL,due_at='' WHERE id IN
        (SELECT id FROM mail_backup_items WHERE state='waiting' AND due_at<=?1 ORDER BY due_at,id LIMIT 50)")?.execute([at])?;
    Ok(())
}

// Share the run gate between progress and the retry transaction.
pub(super) fn retry_block(db: &Connection, run: &str) -> Result<Option<String>, AppError> {
    db.prepare_cached(
        "SELECT CASE
        WHEN s.detached_at IS NOT NULL THEN 'sourceDetached'
        WHEN s.version<>r.binding_version THEN 'bindingChanged'
        WHEN r.policy_epoch IS NULL THEN NULL
        WHEN p.state IS NULL OR p.state='off' THEN 'disabled'
        WHEN p.epoch<>r.policy_epoch THEN 'policyChanged'
        WHEN p.state='paused' THEN 'paused' END
        FROM mail_backup_runs r JOIN mail_backup_sources s ON s.id=r.source_id
        LEFT JOIN mail_backup_policies p ON p.source_id=r.source_id WHERE r.id=?1",
    )?
    .query_row([run], |r| r.get(0))
    .optional()?
    .ok_or_else(conflict)
}

pub(in crate::storage) const RETRYABLE: &str = concat!("(i.state='failed' OR (i.state='waiting' AND i.due_at<=?2)) AND i.reason IN
            ('authentication','providerPolicy','network','protocol','storage','fileUnavailable','corrupt','unavailable','rateLimited')
            AND NOT EXISTS(SELECT 1 FROM mail_backup_blocked b WHERE b.id=i.id)
            AND EXISTS(SELECT 1 FROM mail_backup_runs r JOIN mail_backup_sources s ON s.id=r.source_id
                WHERE r.id=i.run_id AND r.state IN ('partial','running')
                AND (EXISTS(SELECT 1 FROM mail_backup_blob_holds h WHERE h.owner_kind='item' AND h.owner_id=i.id AND h.source_id=r.source_id)
                    OR EXISTS(SELECT 1 FROM messages m JOIN folders f ON f.id=m.folder_id
                        LEFT JOIN message_versions v ON v.message_id=m.id
                        WHERE m.id=i.current_id AND m.account_id=s.account_id AND m.mailbox_source_id=s.mailbox_source_id
                        AND m.remote_state='present' AND f.selectable=1
                        AND coalesce(v.position_version,0)=coalesce(i.current_position,i.position_version)
                        AND coalesce(v.content_version,0)=coalesce(i.current_content,i.content_version)))
                AND (i.state<>'failed' OR NOT EXISTS(SELECT 1 FROM mail_backup_move_conflicts x
                    WHERE x.source_id=r.source_id AND x.message_id=i.current_id
                    AND x.content_version=coalesce(i.current_content,i.content_version)))
                AND ",active_selection!(),")");

impl MailxCore {
    pub fn retry_mail_backup(&self, run: &str) -> Result<(), AppError> {
        let mut service = self.accounts()?;
        let tx = service
            .storage_mut()
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if retry_block(&tx, run)?.is_some()
            || tx.execute(
                "UPDATE mail_backup_runs SET state='running',version=version+1
            WHERE id=?1 AND state IN ('partial','running')",
                [run],
            )? == 0
        {
            return Err(conflict());
        }
        let changed = tx.execute(
            &format!(
                "UPDATE mail_backup_items AS i SET state='queued',due_at='',reason=NULL,lease=lease+1
            WHERE run_id=?1 AND {RETRYABLE}"
            ),
            params![run, now()],
        )?;
        if changed==0 && tx.query_row("SELECT EXISTS(SELECT 1 FROM mail_backup_items WHERE run_id=?1 AND state='waiting')",[run],|r|r.get::<_,bool>(0))?{
            return Ok(());
        }
        if changed == 0 {
            return Err(conflict());
        }
        tx.commit()?;
        self.backup_notify.notify_one();
        Ok(())
    }
}

pub(crate) fn delay(db: &Connection) -> Result<Duration, AppError> {
    let due: Option<String> = if writes_paused(db)? {
        db.query_row(
            "SELECT write_retry_at FROM mail_backup_scheduler WHERE singleton=1",
            [],
            |r| r.get(0),
        )?
    } else {
        db.query_row("SELECT min(deadline) FROM (
                SELECT min(due_at) AS deadline FROM mail_backup_items WHERE state='waiting'
                UNION ALL SELECT min(retry_at) FROM mail_backup_limits WHERE retry_at>strftime('%Y-%m-%dT%H:%M:%fZ','now')
                UNION ALL SELECT min(c.due_at) FROM mail_backup_review_cursor c JOIN mail_backup_policy_folders f USING(folder_id)
                JOIN mail_backup_policies p USING(source_id) WHERE p.state='enabled')",[],|r|r.get(0))?
    };
    let interval = Duration::from_secs(900);
    Ok(due
        .and_then(|value| value.parse::<DateTime<Utc>>().ok())
        .map_or(interval, |at| {
            (at - Utc::now())
                .to_std()
                .unwrap_or_default()
                .clamp(Duration::from_millis(100), interval)
        }))
}

/// Resume an interrupted page before beginning the next periodic pass. New
/// arrivals are registered in the sync transaction even behind this cursor.
pub(crate) fn review(db: &mut Connection) -> Result<bool, AppError> {
    let tx = db.transaction()?;
    let Some((folder, generation, uid)) = tx
        .prepare_cached(
            "SELECT c.folder_id,c.generation,c.uid
        FROM mail_backup_review_cursor c JOIN mail_backup_policy_folders f USING(folder_id)
        JOIN mail_backup_policies p USING(source_id) WHERE p.state='enabled' AND c.due_at<=?1
        ORDER BY c.due_at,c.folder_id LIMIT 1",
        )?
        .query_row([now()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .optional()?
    else {
        return Ok(false);
    };
    let page = tx
        .prepare_cached(PAGE)?
        .query_map(params![folder, generation, uid, 50], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for group in page.chunk_by(|a, b| a.0 == b.0) {
        increment::receive(
            &tx,
            &folder,
            group[0].0,
            &group.iter().map(|p| p.1).collect::<Vec<_>>(),
        )?;
    }
    if page.len() == 50 {
        let (last_gen, last_uid) = page[49];
        tx.execute(
            "UPDATE mail_backup_review_cursor SET generation=?2,uid=?3 WHERE folder_id=?1",
            params![folder, last_gen, last_uid],
        )?;
    } else {
        tx.execute("UPDATE mail_backup_review_cursor SET generation=-1,uid=-1,due_at=?2 WHERE folder_id=?1",
            params![folder,after(Utc::now(),Duration::from_secs(900))])?;
    }
    tx.commit()?;
    Ok(true)
}

/// Publish the summary first. Readers switch to it atomically even if the
/// process stops halfway through deleting the historical details.
pub(crate) fn compact(db: &mut Connection) -> Result<bool, AppError> {
    let tx = db.transaction()?;
    if super::cleanup::prune(&tx)? {
        tx.commit()?;
        return Ok(true);
    }
    let candidate=tx.prepare_cached("SELECT (SELECT id FROM mail_backup_runs r WHERE r.source_id=s.id
        AND state IN ('complete','empty') AND compacted=0 ORDER BY created_at DESC,id DESC LIMIT 1 OFFSET 100) AS run
        FROM mail_backup_sources s WHERE run IS NOT NULL LIMIT 1")?.query_row([],|r|r.get::<_,String>(0)).optional()?;
    let Some(id) = candidate else {
        return Ok(false);
    };
    tx.execute("INSERT INTO mail_backup_summaries(run_id,saved,copies,added) SELECT ?1,
        (SELECT count(*) FROM mail_backup_items WHERE run_id=?1 AND state='saved'),count(*),count(*) FILTER(WHERE added=1)
        FROM mail_backup_receipts WHERE run_id=?1 ON CONFLICT DO NOTHING",[&id])?;
    let removed=tx.execute("DELETE FROM mail_backup_items WHERE id IN (SELECT id FROM mail_backup_items WHERE run_id=?1 LIMIT 50)",[&id])?;
    if removed < 50 {
        let receipts = tx.execute(
            "DELETE FROM mail_backup_receipts WHERE run_id=?1 AND copy_id IN
            (SELECT copy_id FROM mail_backup_receipts WHERE run_id=?1 LIMIT 50)",
            [&id],
        )?;
        if receipts < 50 {
            tx.execute("DELETE FROM mail_backup_run_folders WHERE run_id=?1", [&id])?;
            tx.execute("UPDATE mail_backup_runs SET compacted=1 WHERE id=?1", [&id])?;
        }
    }
    tx.commit()?;
    Ok(true)
}
