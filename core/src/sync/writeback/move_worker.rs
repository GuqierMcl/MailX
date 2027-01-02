//! The move worker owns every actual write. A persisted attempt with no
//! completion is read-only on restart, even if the old UID still exists.
use crate::{
    AppError,
    accounts::{AccountService, lock_service},
    imap::{
        ImapError, Session,
        moves::{MoveReplies, Presence},
    },
    storage::moves::{
        PendingMove,
        journal::{Command, Receipt, Step},
        settlement::{Decision, Outcome},
    },
};
use std::{collections::BTreeMap, sync::Mutex};

pub(crate) trait MoveStore: Send + Sync {
    fn source(
        &self,
        row: &PendingMove,
    ) -> Result<Option<crate::storage::message_identity::Position>, AppError>;
    fn conflict(&self, row: &PendingMove, uid: u32) -> Result<bool, AppError>;
    fn prepare(&self, rows: &mut [PendingMove], command: Command) -> Result<bool, AppError>;
    fn save(&self, rows: &mut [PendingMove], receipts: &[Receipt]) -> Result<Vec<bool>, AppError>;
    fn settle(&self, row: &PendingMove, decision: Decision) -> Result<Outcome, AppError>;
}
impl MoveStore for Mutex<AccountService> {
    fn source(
        &self,
        row: &PendingMove,
    ) -> Result<Option<crate::storage::message_identity::Position>, AppError> {
        crate::storage::message_identity::move_source(&lock_service(self).storage().db, row)
    }
    fn conflict(&self, row: &PendingMove, uid: u32) -> Result<bool, AppError> {
        crate::storage::message_identity::move_conflict(&lock_service(self).storage().db, row, uid)
    }
    fn prepare(&self, rows: &mut [PendingMove], command: Command) -> Result<bool, AppError> {
        lock_service(self)
            .storage_mut()
            .prepare_move_command(rows, command)
    }
    fn save(&self, rows: &mut [PendingMove], receipts: &[Receipt]) -> Result<Vec<bool>, AppError> {
        lock_service(self)
            .storage_mut()
            .save_move_receipts(rows, receipts)
    }
    fn settle(&self, row: &PendingMove, decision: Decision) -> Result<Outcome, AppError> {
        lock_service(self).storage_mut().settle_move(row, decision)
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct MoveReport {
    pub moved: usize,
    pub given_back: usize,
    pub pending: usize,
    pub unresolved: usize,
    pub waiting: usize,
}
impl MoveReport {
    pub(super) fn record(&mut self, store: &dyn MoveStore, row: &PendingMove, decision: Decision) {
        self.record_outcome(store.settle(row, decision));
    }
    pub(super) fn record_outcome(&mut self, result: Result<Outcome, AppError>) {
        match result {
            Ok(Outcome::Confirmed(_)) => self.moved += 1,
            Ok(Outcome::Returned) => self.given_back += 1,
            Ok(Outcome::Pending) => self.pending += 1,
            Ok(Outcome::Unresolved) => self.unresolved += 1,
            Ok(Outcome::Retry) | Err(_) => self.waiting += 1,
            Ok(Outcome::Stale) => (),
        }
    }
}

fn verify(reason: &'static str, pending: bool, source_gone: bool) -> Decision {
    Decision::Verify {
        reason,
        pending,
        source_gone,
    }
}

/// Disconnection does not erase the outcomes already added to the report.
pub(crate) async fn push_moves(
    session: &mut Session,
    store: &dyn MoveStore,
    rows: Vec<PendingMove>,
    report: &mut MoveReport,
) -> Result<(), ImapError> {
    let mut groups = BTreeMap::new();
    let mut resume_rows = Vec::new();
    let mut ready = Vec::new();
    for row in rows {
        if row.progress.step == Step::Unsent {
            groups
                .entry((
                    row.folder_id.clone(),
                    row.uid_validity,
                    row.target_folder_id.clone(),
                ))
                .or_insert_with(Vec::new)
                .push(row);
        } else {
            resume_rows.push(row);
        }
    }
    // Collect receipts across physical commands first. A second batch may
    // claim the same destination as the first. Neither may then remove a source.
    let sent = async {
        for (_, rows) in groups {
            let mut by_uid: BTreeMap<_, _> = rows.into_iter().map(|m| (m.uid, m)).collect();
            let uids: Vec<_> = by_uid.keys().copied().collect();
            for chunk in crate::imap::uid_chunks(&uids) {
                for run in session.move_runs(chunk)? {
                    let mut batch: Vec<_> =
                        run.iter().filter_map(|uid| by_uid.remove(uid)).collect();
                    send_batch(
                        session,
                        store,
                        &mut batch,
                        &run,
                        report,
                        &mut ready,
                        &mut resume_rows,
                    )
                    .await?;
                }
            }
        }
        Ok::<_, ImapError>(())
    }
    .await;
    let mut claims = BTreeMap::new();
    let destination = |row: &PendingMove| {
        (
            row.target_folder_id.clone(),
            row.target_uid_validity,
            row.progress.receipt_uid,
        )
    };
    for row in resume_rows.iter().chain(ready.iter().map(|(row, _)| row)) {
        if row.progress.receipt_uid.is_some() {
            *claims.entry(destination(row)).or_insert(0u32) += 1;
        }
    }
    for (row, uid) in ready {
        report.record(store, &row, Decision::Land(uid));
    }
    sent?;
    for mut row in resume_rows {
        if claims.get(&destination(&row)).is_some_and(|&n| n > 1) {
            report.record(store, &row, verify("invalid_mapping", false, false));
        } else {
            resume(session, store, &mut row, report).await?;
        }
    }
    Ok(())
}

async fn send_batch(
    session: &mut Session,
    store: &dyn MoveStore,
    rows: &mut [PendingMove],
    uids: &[u32],
    report: &mut MoveReport,
    ready: &mut Vec<(PendingMove, u32)>,
    resume_rows: &mut Vec<PendingMove>,
) -> Result<(), ImapError> {
    let copy = !session.supports("MOVE");
    let stop = |rows: &[PendingMove], report: &mut MoveReport, decision: Decision| {
        for m in rows {
            report.record(store, m, decision);
        }
    };
    if copy && (!session.supports("UIDPLUS") || rows[0].source_is_all_mail) {
        stop(rows, report, Decision::Return);
        return Ok(());
    }
    let first = &rows[0];
    let target = first.target_remote_name.clone();
    let info = match session.examine(&target).await {
        Ok(info) => info,
        Err(e) if e.session_usable() => {
            stop(rows, report, Decision::Refused);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let source = match session.select(&first.folder_remote_name).await {
        Ok(info) => info,
        Err(e) if e.session_usable() => {
            stop(rows, report, Decision::Refused);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if source.uid_validity != first.uid_validity {
        stop(rows, report, verify("source_changed", false, false));
        return Ok(());
    }
    if source.read_only {
        stop(rows, report, Decision::Refused);
        return Ok(());
    }
    for row in rows.iter_mut() {
        row.target_uid_validity = Some(info.uid_validity);
        row.target_uid_next = info.uid_next.filter(|n| *n > 0);
    }
    let command = if copy { Command::Copy } else { Command::Move };
    if !store.prepare(rows, command).unwrap_or(false) {
        report.waiting += rows.len();
        return Ok(());
    }
    let mut replies = MoveReplies::new(info.uid_validity, uids);
    let result = session.move_once(uids, &target, copy, &mut replies).await;
    let receipts: Vec<_> = rows
        .iter()
        .map(|m| {
            match replies
                .target(m.uid)
                .filter(|uid| m.target_uid_next.is_none_or(|n| *uid >= n))
            {
                Some(uid) if result.is_ok() => Receipt::Target(uid),
                Some(uid) => Receipt::UncertainTarget(uid),
                None => Receipt::Unknown,
            }
        })
        .collect();
    let Ok(saved) = store.save(rows, &receipts) else {
        report.waiting += rows.len();
        return result;
    };
    if let Err(err) = &result
        && !err.session_usable()
    {
        return result;
    }
    let mut candidates = Vec::new();
    for (row, saved) in rows.iter_mut().zip(saved) {
        if !saved {
            report.waiting += 1;
            continue;
        }
        match (row.progress.step, row.progress.receipt_uid) {
            (Step::Moved, Some(uid)) => ready.push((row.clone(), uid)),
            (Step::Unknown, None) if !copy && result.is_ok() => {
                let email =
                    store
                        .source(row)
                        .ok()
                        .flatten()
                        .and_then(|source| match source.evidence {
                            crate::storage::message_identity::Evidence::Imap(
                                value @ crate::mail::compatibility::ProviderIdentity::EmailId(_),
                            ) => Some(value),
                            _ => None,
                        });
                if row.target_uid_next.is_some()
                    && (row.message_id_header.is_some() || email.is_some())
                {
                    candidates.push((row, email));
                } else {
                    report.record(store, row, verify("no_mapping", true, false));
                }
            }
            _ => resume_rows.push(row.clone()),
        }
    }
    if candidates.is_empty() {
        return Ok(());
    }
    // Only a candidate hint. Even a single matching header cannot authorize a landing.
    let selected = match session.examine(&target).await {
        Ok(current) => Some(current),
        Err(e) if e.session_usable() => None,
        Err(e) => return Err(e),
    };
    for (m, email) in candidates {
        let mut reason = "no_mapping";
        if let (Some(current), Some(from)) = (selected, m.target_uid_next) {
            if current.uid_validity != info.uid_validity {
                reason = "target_changed";
            } else {
                let found = if let Some(value) = email {
                    session
                        .search_move_identity(&value, Some(from), current.uid_validity)
                        .await
                        .map(Some)
                } else if let Some(header) = m.message_id_header.as_deref() {
                    session.search_moved(from, header, current).await
                } else {
                    Ok(None)
                };
                match found {
                    Ok(Some(uids)) if !uids.is_empty() => reason = "header_candidates",
                    Err(e) if !e.session_usable() => return Err(e),
                    _ => (),
                }
            }
        }
        report.record(store, m, verify(reason, reason != "target_changed", false));
    }
    Ok(())
}

pub(crate) async fn target_presence(
    session: &mut Session,
    m: &PendingMove,
) -> Result<Presence, ImapError> {
    let (Some(uid), Some(generation)) = (m.progress.receipt_uid, m.target_uid_validity) else {
        return Ok(Presence::Unknown);
    };
    let info = session.examine(&m.target_remote_name).await?;
    if info.uid_validity != generation {
        return Ok(Presence::ChangedGeneration);
    }
    session.move_presence(uid, generation).await
}

async fn resume(
    session: &mut Session,
    store: &dyn MoveStore,
    m: &mut PendingMove,
    report: &mut MoveReport,
) -> Result<(), ImapError> {
    let decision = match inspect(session, store, m).await {
        Ok(Some(decision)) => decision,
        Ok(None) => {
            report.waiting += 1;
            return Ok(());
        }
        Err(e) if e.session_usable() => verify("inconclusive", true, false),
        Err(e) => return Err(e),
    };
    report.record(store, m, decision);
    Ok(())
}

fn save_one(store: &dyn MoveStore, m: &mut PendingMove, receipt: Receipt) -> bool {
    store
        .save(std::slice::from_mut(m), &[receipt])
        .is_ok_and(|v| v == [true])
}

/// The only removable source is a verified, still-live original with a proven
/// copy and a durable checkpoint immediately preceding the authorized step.
async fn inspect(
    session: &mut Session,
    store: &dyn MoveStore,
    m: &mut PendingMove,
) -> Result<Option<Decision>, ImapError> {
    if let Some(uid) = m.progress.receipt_uid
        && store.conflict(m, uid).unwrap_or(true)
    {
        return Ok(Some(verify("target_conflict", false, false)));
    }
    let target = target_presence(session, m).await?;
    let source = session.select(&m.folder_remote_name).await?;
    if source.uid_validity != m.uid_validity {
        return Ok(Some(verify("source_changed", false, false)));
    }
    let mut presence = session.move_presence(m.uid, m.uid_validity).await?;
    let usable = Presence::Present { deleted: false };
    let removing = Presence::Present { deleted: true };
    let can_remove = target == usable
        && !source.read_only
        && session.supports("UIDPLUS")
        && !m.source_is_all_mail;
    if can_remove && presence == usable && m.progress.step == Step::Copied {
        if !store
            .prepare(std::slice::from_mut(m), Command::MarkDeleted)
            .unwrap_or(false)
        {
            return Ok(None);
        }
        session.mark_move_deleted_once(m.uid).await?;
        if !save_one(store, m, Receipt::Marked) {
            return Ok(None);
        }
        presence = session.move_presence(m.uid, m.uid_validity).await?;
    }
    if can_remove && presence == removing && m.progress.step == Step::Marked {
        if !store
            .prepare(std::slice::from_mut(m), Command::Expunge)
            .unwrap_or(false)
        {
            return Ok(None);
        }
        session.expunge_move_once(m.uid).await?;
        presence = session.move_presence(m.uid, m.uid_validity).await?;
    }
    let decision = match (presence, m.progress.receipt_uid) {
        (Presence::ChangedGeneration, _) => verify("source_changed", false, false),
        _ if target == Presence::ChangedGeneration && presence != usable => {
            verify("target_changed", false, presence == Presence::Absent)
        }
        (Presence::Absent, Some(uid)) if target == usable && m.progress.step == Step::Moved => {
            Decision::Land(uid)
        }
        (Presence::Absent, Some(uid)) if target == usable => {
            let receipt = if m.progress.step == Step::Expunging {
                Receipt::Expunged
            } else {
                Receipt::SourceAbsent
            };
            if !save_one(store, m, receipt) {
                return Ok(None);
            }
            Decision::Land(uid)
        }
        (Presence::Absent, _) => verify("missing_source", true, true),
        (Presence::Present { deleted: false }, _) => Decision::Return,
        (Presence::Present { deleted: true }, _) => verify("source_marked", true, false),
        (Presence::Unknown, _) => verify("inconclusive", true, false),
    };
    Ok(Some(decision))
}
