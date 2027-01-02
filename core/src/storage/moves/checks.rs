//! Read-only verification is separate from the command journal. Reading work
//! never claims it. Only a completed check of an unchanged snapshot can spend it.
use super::{
    PendingMove, Storage, Utc,
    journal::{Progress, Step},
    recovery::{self, RecoveryKey},
    search_index,
    settlement::{self, Outcome},
    timestamp,
};
use crate::{AppError, ErrorCode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

pub(in crate::storage) const TARGET_SEEN: &str = "UPDATE message_move_resolutions
    SET evidence_version=evidence_version+1,target_seen=1,updated_at=?4
    WHERE target_folder_id=?1 AND target_uid_validity=?2 AND receipt_uid=?3 AND target_seen=0";

pub(in crate::storage) const DUE: &str = "SELECT message_id FROM message_move_resolutions
    WHERE account_id=?1 AND mailbox_source_id=?2 AND message_id>?3
    AND (state='pending' OR checked_version<evidence_version) ORDER BY message_id LIMIT 32";

pub(in crate::storage) const SNAPSHOT:&str="SELECT r.batch_id,r.account_id,r.mailbox_source_id,a.revision,r.position_version,
    r.attempt_id,r.step,r.receipt_uid,r.receipt_remote_id,r.receipt_change_key,r.folder_id,r.uid_validity,r.uid,
    r.target_folder_id,r.target_uid_validity,r.target_uid_next,r.state,r.evidence_version,r.checks,r.reason,
    f.remote_name,t.remote_name,c.uid_validity,d.uid_validity,t.role,m.folder_id,coalesce((SELECT position_version FROM message_versions WHERE message_id=m.id),0),
    m.folder_id=r.folder_id AND m.uid_validity=r.uid_validity AND m.uid=r.uid,
    coalesce(gs.item_id,es.item_id),coalesce(gt.uid,et.uid),m.remote_state,r.method IS 'move',
    coalesce(gs.change_key, es.change_key), gs.item_id IS NOT NULL, e.revision,
    e.message_id IS NOT NULL AND (e.rebound OR e.item_id IS NOT coalesce(gs.item_id,es.item_id)
      OR (e.backend='graph')<>(gs.item_id IS NOT NULL)),
    e.revision IS 0 AND e.change_key IS coalesce(gs.change_key,es.change_key)
      AND e.content_version=coalesce((SELECT content_version FROM message_versions WHERE message_id=m.id),0)
    FROM message_move_resolutions r
    JOIN accounts a ON a.id=r.account_id AND a.mailbox_source_id=r.mailbox_source_id
    JOIN messages m ON m.id=r.message_id AND m.sync_link_state='detached'
      AND m.account_id=r.account_id AND m.mailbox_source_id=r.mailbox_source_id
    LEFT JOIN folders f ON f.id=r.folder_id AND f.account_id=r.account_id AND f.selectable=1 AND f.mailbox_source_id=r.mailbox_source_id
    LEFT JOIN folders t ON t.id=r.target_folder_id AND t.account_id=r.account_id AND t.selectable=1 AND t.mailbox_source_id=r.mailbox_source_id
    LEFT JOIN folder_sync_cursors c ON c.folder_id=f.id
    LEFT JOIN folder_sync_cursors d ON d.folder_id=t.id
    LEFT JOIN move_content_evidence e ON e.message_id=r.message_id
    LEFT JOIN graph_items gs ON r.uid_validity=1 AND gs.folder_id=f.id AND gs.uid=r.uid AND gs.mailbox_source_id=r.mailbox_source_id AND gs.account_id=r.account_id
    LEFT JOIN ews_items es ON r.uid_validity=1 AND es.folder_id=f.id AND es.uid=r.uid AND es.mailbox_source_id=r.mailbox_source_id AND es.account_id=r.account_id
    LEFT JOIN graph_items gt ON r.method='graph' AND gt.folder_id=t.id AND gt.item_id=r.receipt_remote_id AND gt.mailbox_source_id=r.mailbox_source_id AND gt.account_id=r.account_id
    LEFT JOIN ews_items et ON r.method='ews' AND et.folder_id=t.id AND et.item_id=r.receipt_remote_id AND et.mailbox_source_id=r.mailbox_source_id AND et.account_id=r.account_id
    WHERE r.message_id=?1 AND (r.state='pending' OR r.checked_version<r.evidence_version)";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Check {
    pub row: PendingMove,
    pub source_item: Option<String>,
    source_key: Option<String>,
    graph: bool,
    mapping_revision: Option<i64>,
    rebound: bool,
    unchanged: bool,
    pub target_uid: Option<u32>,
    pub gmail: Option<u64>,
    pub ambiguous: bool,
    native_move: bool,
    pending: bool,
    evidence: i64,
    checks: i64,
    reason: String,
    source_generation: Option<u32>,
    target_generation: Option<u32>,
    role: Option<String>,
    folder: String,
    position: i64,
    original: bool,
    remote_state: String,
}

/// No operation here can authorize another remote mutation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Observation {
    SourceUsable,
    SourceVersion(Option<String>),
    SourceAbsent { target_verified: bool },
    GmailTarget(u32),
    Inconclusive,
}

impl Check {
    pub(crate) fn can_query_source(&self) -> bool {
        self.original
            && self.source_generation == Some(self.row.uid_validity)
            && !self.row.folder_remote_name.is_empty()
    }
    pub(crate) fn can_query_target(&self) -> bool {
        self.role.is_some()
            && self.row.target_uid_validity.is_some()
            && (self.target_generation.is_none()
                || self.target_generation == self.row.target_uid_validity)
    }
}

fn snapshot(db: &Connection, id: &str) -> Result<Option<Check>, AppError> {
    let result = db
        .prepare_cached(SNAPSHOT)?
        .query_row([id], |r| {
            let receipt_uid = r.get(7)?;
            let step: String = r.get(6)?;
            Ok((
                step,
                Check {
                    row: PendingMove {
                        message_id: id.to_owned(),
                        progress: Progress {
                            batch_id: r.get(0)?,
                            account_id: r.get(1)?,
                            source_id: r.get(2)?,
                            revision: r.get(3)?,
                            position: r.get(4)?,
                            attempt: r.get(5)?,
                            step: Step::Unknown,
                            receipt_uid,
                            remote_id: r.get(8)?,
                            change_key: r.get(9)?,
                        },
                        folder_id: r.get(10)?,
                        uid_validity: r.get(11)?,
                        uid: r.get(12)?,
                        target_folder_id: r.get(13)?,
                        target_uid_validity: r.get(14)?,
                        target_uid_next: r.get(15)?,
                        message_id_header: None,
                        attempts: 0,
                        folder_remote_name: r.get::<_, Option<String>>(20)?.unwrap_or_default(),
                        target_remote_name: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
                    },
                    pending: r.get::<_, String>(16)? == "pending",
                    evidence: r.get(17)?,
                    checks: r.get(18)?,
                    reason: r.get(19)?,
                    source_generation: r.get(22)?,
                    target_generation: r.get(23)?,
                    role: r.get(24)?,
                    folder: r.get(25)?,
                    position: r.get(26)?,
                    original: r.get(27)?,
                    source_item: r.get(28)?,
                    target_uid: receipt_uid.or(r.get(29)?),
                    remote_state: r.get(30)?,
                    native_move: r.get(31)?,
                    source_key: r.get(32)?,
                    graph: r.get(33)?,
                    mapping_revision: r.get(34)?,
                    rebound: r.get(35)?,
                    unchanged: r.get(36)?,
                    gmail: None,
                    ambiguous: false,
                },
            ))
        })
        .optional()?;
    let Some((step, mut check)) = result else {
        return Ok(None);
    };
    check.row.progress.step = Step::parse(&step)?;
    if check.native_move
        && check.row.progress.receipt_uid.is_none()
        && check.row.progress.attempt.is_some()
        && matches!(check.row.progress.step, Step::Unknown | Step::Moving)
        && let Some(source) = crate::storage::message_identity::move_source(db, &check.row)?
        && let crate::storage::message_identity::Evidence::Imap(
            crate::mail::compatibility::ProviderIdentity::Gmail(id),
        ) = source.evidence
    {
        check.gmail = Some(id);
        for candidate in crate::storage::message_identity::find_related_messages(db, &source)? {
            if candidate.folder == check.row.target_folder_id
                && Some(candidate.generation) == check.row.target_uid_validity
            {
                if check.target_uid.is_some() {
                    // The snapshot must be independent of hash iteration order.
                    check.target_uid = None;
                    check.ambiguous = true;
                    break;
                }
                check.target_uid = Some(candidate.uid);
            }
        }
    }
    Ok(Some(check))
}

impl Storage {
    pub(crate) fn move_checks(
        &self,
        account: &str,
        source: &str,
        after: &str,
    ) -> Result<Vec<Check>, AppError> {
        let mut checks = Vec::new();
        let mut statement = self.db.prepare_cached(DUE)?;
        for id in statement.query_map(params![account, source, after], |r| r.get::<_, String>(0))? {
            if let Some(check) = snapshot(&self.db, &id?)? {
                checks.push(check)
            }
        }
        Ok(checks)
    }

    /// A request joins a pending check. Repeated clicks during the same
    /// network read must not invalidate its result or cause another query.
    pub(crate) fn request_move_check(&mut self, key: &RecoveryKey) -> Result<bool, AppError> {
        let tx = self.db.transaction()?;
        key.check(&tx)?;
        let n = tx.execute(
            "UPDATE message_move_resolutions SET evidence_version=evidence_version+1
            WHERE message_id=?1 AND state='unresolved' AND checked_version=evidence_version",
            [&key.message],
        )?;
        tx.commit()?;
        Ok(n == 1)
    }

    pub(crate) fn finish_move_check(
        &mut self,
        check: &Check,
        seen: Observation,
    ) -> Result<Outcome, AppError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = &check.row;
        if snapshot(&tx, &row.message_id)?.as_ref() != Some(check) {
            return Ok(Outcome::Stale);
        }
        let stamp = timestamp(Utc::now());
        let outcome = decide(&tx, check, &seen)?;
        let (confirmed, returned) = (
            matches!(outcome, Outcome::Confirmed(_)),
            outcome == Outcome::Returned,
        );
        if confirmed || returned {
            tx.execute(
                "DELETE FROM message_move_resolutions WHERE message_id=?1",
                [&row.message_id],
            )?;
            crate::storage::backup::movement::resolved(
                &tx,
                &row.message_id,
                row.progress.position,
                check.position,
            )?;
            // The header pass may have finished while this row was isolated.
            // Both outcomes below refresh search before publishing the row.
            crate::storage::category_backfill::repair_names(&tx, &row.message_id)?;
            let folder = if returned {
                &row.folder_id
            } else {
                &row.target_folder_id
            };
            if !matches!(&outcome, Outcome::Confirmed(change) if change.absorbed.is_some()) {
                tx.execute(
                    "UPDATE folders SET unread_count=unread_count+1 WHERE id=?1 AND synced_at<>''
                     AND EXISTS(SELECT 1 FROM messages WHERE id=?2 AND is_read=0)",
                    params![folder, row.message_id],
                )?;
            }
            if confirmed {
                let role = check
                    .role
                    .as_deref()
                    .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
                settlement::finish_landing(&tx, row, role, &stamp)?;
            } else {
                search_index::refresh_message(&tx, &row.message_id)?;
                crate::storage::flag_changes::reconcile_object_flags(
                    &tx,
                    &[&row.message_id],
                    &stamp,
                )?;
            }
            recovery::remove_empty_retention(&tx, &check.folder)?;
        } else {
            if matches!(
                seen,
                Observation::SourceAbsent { .. } | Observation::GmailTarget(_)
            ) && check.can_query_source()
            {
                tx.execute("UPDATE messages SET remote_state='deleted' WHERE id=?1 AND remote_state='present'",[&row.message_id])?;
            }
            tx.execute("UPDATE message_move_resolutions SET checked_version=evidence_version,checks=checks+1,
                     state='unresolved',updated_at=?2 WHERE message_id=?1",params![row.message_id,stamp])?;
        }
        let counted = tx.execute("UPDATE message_move_batches SET pending=pending-?2,unresolved=unresolved+?2-?3-?4,
            confirmed=confirmed+?3,returned=returned+?4,result_version=result_version+1,updated_at=?5
            WHERE batch_id=?1 AND account_id=?6 AND mailbox_source_id=?7",
            params![row.progress.batch_id,check.pending,confirmed,returned,stamp,row.progress.account_id,row.progress.source_id])?;
        if counted != 1 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        tx.commit()?;
        if matches!(outcome, Outcome::Confirmed(_)) {
            self.backup_notify.notify_one()
        }
        Ok(outcome)
    }
}

/// The parent proves location only. Compare both the freshly queried key and
/// the entire local mapping history before making an old body current again.
fn revalidate_source(
    tx: &Transaction<'_>,
    check: &Check,
    key: Option<&str>,
) -> Result<bool, AppError> {
    let row = &check.row;
    let Some(item) = &check.source_item else {
        return Ok(false);
    };
    if check.rebound {
        return Ok(false);
    }
    let key = key.filter(|s| !s.trim().is_empty());
    if key.is_some() && check.unchanged && key == check.source_key.as_deref() {
        return Ok(true);
    }
    if key != check.source_key.as_deref() {
        // Update the isolated mapping before relinking so replaying this key
        // in the next sync cannot invalidate the same version a second time.
        let sql = if check.graph {
            "UPDATE graph_items SET change_key=?1 WHERE folder_id=?2 AND item_id=?3 AND uid=?4 AND account_id=?5 AND mailbox_source_id=?6"
        } else {
            "UPDATE ews_items SET change_key=?1 WHERE folder_id=?2 AND item_id=?3 AND uid=?4 AND account_id=?5 AND mailbox_source_id=?6"
        };
        if tx.prepare_cached(sql)?.execute(params![
            key,
            row.folder_id,
            item,
            row.uid,
            row.progress.account_id,
            row.progress.source_id
        ])? != 1
        {
            return Ok(false);
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO message_content_pending(message_id,rebound)
        SELECT id,0 FROM messages WHERE id=?1 AND body_retention<>'authoritative'",
        [&row.message_id],
    )?;
    Ok(true)
}

fn decide(tx: &Transaction<'_>, check: &Check, seen: &Observation) -> Result<Outcome, AppError> {
    let row = &check.row;
    let p = &row.progress;
    if !check.can_query_source() {
        return Ok(Outcome::Unresolved);
    }
    match seen {
        Observation::SourceUsable | Observation::SourceVersion(_)
            if p.step != Step::Moved && check.reason != "missing_remote_id" =>
        {
            match seen {
                Observation::SourceVersion(key)
                    if revalidate_source(tx, check, key.as_deref())? => {}
                Observation::SourceUsable
                    if check.source_item.is_none() && check.mapping_revision.is_none() => {}
                _ => return Ok(Outcome::Unresolved),
            }
            tx.execute("UPDATE messages SET sync_link_state='linked',remote_state='present',updated_at=?2 WHERE id=?1",
                params![row.message_id,timestamp(Utc::now())])?;
            Ok(Outcome::Returned)
        }
        Observation::GmailTarget(_)
        | Observation::SourceAbsent {
            target_verified: true,
        } if check.can_query_target() && p.attempt.is_some() => {
            let uid = match seen {
                Observation::GmailTarget(uid)
                    if check.gmail.is_some()
                        && !check.ambiguous
                        && check.target_uid.is_none_or(|existing| existing == *uid) =>
                {
                    Some(*uid)
                }
                Observation::GmailTarget(_) => return Ok(Outcome::Unresolved),
                _ => check.target_uid,
            };
            let (Some(uid), Some(generation), Some(_)) =
                (uid, check.target_generation, &check.role)
            else {
                return Ok(Outcome::Unresolved);
            };
            let claimed: bool = tx.prepare_cached(settlement::TARGET_CLAIMED)?.query_row(
                params![row.target_folder_id, generation, uid, row.message_id],
                |r| r.get(0),
            )?;
            if uid == 0 || claimed {
                return Ok(Outcome::Unresolved);
            }
            if let Some(remote) = &p.remote_id {
                let conflict: bool = tx
                    .prepare_cached(REMOTE_CLAIMED)?
                    .query_row(params![row.target_folder_id, remote, row.message_id], |r| {
                        r.get(0)
                    })?;
                if conflict || p.step != Step::Moved {
                    return Ok(Outcome::Unresolved);
                }
            } else if !matches!(seen, Observation::GmailTarget(_))
                && (p.receipt_uid != Some(uid) || row.target_uid_next.is_some_and(|min| uid < min))
            {
                return Ok(Outcome::Unresolved);
            }
            if let Some(change) = settlement::land(tx, row, generation, uid)? {
                Ok(Outcome::Confirmed(change))
            } else {
                tx.execute("UPDATE message_move_resolutions SET reason='target_conflict' WHERE message_id=?1", [&row.message_id])?;
                Ok(Outcome::Unresolved)
            }
        }
        _ => Ok(Outcome::Unresolved),
    }
}

pub(in crate::storage) const REMOTE_CLAIMED: &str = "SELECT
    EXISTS(SELECT 1 FROM message_moves WHERE target_folder_id=?1 AND receipt_remote_id=?2 AND message_id<>?3)
    OR EXISTS(SELECT 1 FROM message_move_resolutions WHERE target_folder_id=?1 AND receipt_remote_id=?2 AND message_id<>?3)";
