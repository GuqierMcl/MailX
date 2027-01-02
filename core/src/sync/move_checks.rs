//! The account's existing authenticated round is the only scheduler. An
//! incomplete read leaves the evidence version untouched for the next round.
use super::{
    manager::{Shared, SyncError, WorkerToken, with_store},
    writeback::{WriteBackReport, move_worker::target_presence},
};
use crate::{
    ews::EwsClient,
    graph::GraphClient,
    imap::{ImapError, Session, moves::Presence},
    storage::moves::{
        checks::{Check, Observation},
        settlement::Outcome,
    },
};
use std::sync::Arc;

pub(super) enum Reader<'a> {
    Imap(&'a mut Session),
    Graph(&'a GraphClient),
    Ews(&'a mut EwsClient),
}

impl Reader<'_> {
    async fn parent(&mut self, id: &str) -> Result<Option<(String, Option<String>)>, ImapError> {
        match self {
            Self::Graph(client) => client.item_parent(id).await.map_err(super::graph::error),
            Self::Ews(client) => client.item_parent(id).await.map_err(super::ews::error),
            Self::Imap(_) => unreachable!(),
        }
    }
    async fn read(&mut self, check: &Check) -> Result<Observation, ImapError> {
        use Observation::*;
        if !check.can_query_source() {
            return Ok(Inconclusive);
        }
        let m = &check.row;
        if let Self::Imap(session) = self {
            let info = session.examine(&m.folder_remote_name).await?;
            if info.uid_validity != m.uid_validity {
                return Ok(Inconclusive);
            }
            return Ok(match session.move_presence(m.uid, m.uid_validity).await? {
                Presence::Present { deleted: false } => SourceUsable,
                Presence::Absent if check.gmail.is_some() && check.can_query_target() => {
                    let target = session.examine(&m.target_remote_name).await?;
                    if Some(target.uid_validity) != m.target_uid_validity || check.ambiguous {
                        return Ok(Inconclusive);
                    }
                    let uid = if session.identity_capability()
                        == Some(crate::mail::compatibility::IdentityCapability::Gmail)
                    {
                        let value = crate::mail::compatibility::ProviderIdentity::Gmail(
                            check.gmail.unwrap_or_default(),
                        );
                        let matches = session
                            .search_move_identity(&value, None, target.uid_validity)
                            .await?;
                        if let [uid] = matches.as_slice() {
                            Some(*uid)
                        } else {
                            None
                        }
                    } else {
                        check.target_uid
                    };
                    if let Some(uid) = uid
                        && check.target_uid.is_none_or(|expected| expected == uid)
                        && session.move_presence(uid, target.uid_validity).await?
                            == (Presence::Present { deleted: false })
                    {
                        GmailTarget(uid)
                    } else {
                        SourceAbsent {
                            target_verified: false,
                        }
                    }
                }
                Presence::Absent => SourceAbsent {
                    target_verified: check.can_query_target()
                        && target_presence(session, m).await?
                            == (Presence::Present { deleted: false }),
                },
                _ => Inconclusive,
            });
        }
        let Some(id) = check.source_item.as_deref() else {
            return Ok(Inconclusive);
        };
        match self.parent(id).await? {
            Some((folder, key)) if folder == m.folder_remote_name => Ok(SourceVersion(key)),
            Some(_) => Ok(Inconclusive),
            None => {
                let target_verified = if let Some(new_id) = m.progress.remote_id.as_deref()
                    && check.can_query_target()
                {
                    self.parent(new_id)
                        .await?
                        .map(|(parent, _)| parent)
                        .as_deref()
                        == Some(m.target_remote_name.as_str())
                } else {
                    false
                };
                Ok(SourceAbsent { target_verified })
            }
        }
    }

    pub(super) async fn run(
        &mut self,
        shared: &Arc<Shared>,
        token: &WorkerToken,
    ) -> Result<(), SyncError> {
        let mut after = String::new();
        loop {
            let batch = shared.move_checks(token, after).await?;
            let Some(last) = batch.last() else {
                return Ok(());
            };
            after = last.row.message_id.clone();
            let more = batch.len() == 32;
            for check in batch {
                let seen = match self.read(&check).await {
                    Ok(seen) => seen,
                    // A failed query spends no check. A mailbox-level refusal
                    // leaves the connection usable for the next item and sync.
                    Err(error) if error.session_usable() => continue,
                    Err(error) => return Err(error.into()),
                };
                let outcome = with_store(shared, token, move |service| {
                    service.storage_mut().finish_move_check(&check, seen)
                })
                .await?;
                let mut report = WriteBackReport::default();
                match outcome {
                    Outcome::Confirmed(_) => report.moved = 1,
                    Outcome::Returned => report.moves_given_back = 1,
                    Outcome::Unresolved => report.moves_unresolved = 1,
                    _ => continue,
                }
                shared.writeback_done(token, &report);
                if report.moved + report.moves_given_back > 0 {
                    shared.wake_writer(&token.account_id);
                }
            }
            if !more {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::backend::MailBackend,
        events::CoreEvent,
        imap::test_writable_session_with,
        storage::moves::{MoveMode, settlement::Decision},
        sync::ews::tests::{emails, fixture_with_ews, item, store},
    };
    use std::sync::Mutex;

    struct RecoveryRound {
        _dir: tempfile::TempDir,
        _service: Arc<Mutex<crate::accounts::AccountService>>,
        events: Arc<Mutex<Vec<crate::MessagesMoved>>>,
        shared: Arc<Shared>,
        token: WorkerToken,
        row: crate::storage::moves::PendingMove,
    }
    fn pending_round() -> RecoveryRound {
        let mut f = fixture_with_ews(None);
        let (account, source) = (
            &f.target.account_id.clone(),
            &f.target.mailbox_source_id.clone(),
        );
        let now = f.now;
        store(&mut f, &[item("src", now)], false);
        let id = emails(&f).remove(0).id;
        let target = f
            .service
            .commit_created_remote_folder(
                account,
                source,
                None,
                "Work",
                "Work",
                None,
                MailBackend::ImapSmtp,
            )
            .unwrap();
        f.service
            .schedule_move(
                &[id],
                &target.id,
                MoveMode::All,
                now,
                chrono::Duration::zero(),
            )
            .unwrap();
        let row = f.service.claim_due_moves(account, now).unwrap().0.remove(0);
        f.service
            .storage_mut()
            .settle_move(
                &row,
                Decision::Verify {
                    reason: "unknown",
                    pending: true,
                    source_gone: false,
                },
            )
            .unwrap();
        assert!(
            f.service
                .claim_due_moves(account, now)
                .unwrap()
                .0
                .is_empty()
        );
        let revision = f.service.get(account).unwrap().revision;
        let service = Arc::new(Mutex::new(f.service));
        let events = Arc::new(Mutex::new(Vec::new()));
        let emitted = events.clone();
        let shared = Shared::test_shared(
            &service,
            Arc::new(move |event: &CoreEvent| {
                if let CoreEvent::Moves(m) = event {
                    emitted.lock().unwrap().push(m.clone());
                }
            }),
        );
        shared.test_init_account(account, source);
        let token = WorkerToken::test_token(
            account.clone(),
            source.clone(),
            MailBackend::ImapSmtp,
            revision,
        );
        RecoveryRound {
            _dir: f._directory,
            _service: service,
            events,
            shared,
            token,
            row,
        }
    }

    #[tokio::test]
    async fn disappearing_folders_emit_the_committed_handoff_only_once() {
        let f = pending_round();
        for _ in 0..2 {
            crate::sync::manager::store_proxy_folders(
                &f.shared,
                &f.token,
                Vec::new(),
                &Default::default(),
            )
            .await
            .unwrap();
        }
        let events = f.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            (events[0].moved, events[0].given_back, events[0].unresolved),
            (0, 0, 1)
        );
    }

    #[tokio::test]
    async fn recovery_only_round_preserves_offline_attempt_and_emits_once() {
        let RecoveryRound {
            _dir,
            _service,
            events,
            shared,
            token,
            row,
        } = pending_round();
        let examine = format!("EXAMINE \"{}\"", row.folder_remote_name);
        let (mut offline, server) = test_writable_session_with(
            "IMAP4rev1",
            vec![(examine.clone(), "* BYE offline\r\n".into())],
        )
        .await;
        assert!(
            Reader::Imap(&mut offline)
                .run(&shared, &token)
                .await
                .is_err()
        );
        server.await.unwrap();
        assert!(events.lock().unwrap().is_empty());
        assert_eq!(
            shared
                .move_checks(&token, String::new())
                .await
                .unwrap()
                .len(),
            1
        );
        let (mut refused, server) = test_writable_session_with(
            "IMAP4rev1",
            vec![(examine.clone(), "{tag} NO unavailable\r\n".into())],
        )
        .await;
        Reader::Imap(&mut refused)
            .run(&shared, &token)
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(
            shared
                .move_checks(&token, String::new())
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(events.lock().unwrap().is_empty());
        let (mut online, server) = test_writable_session_with(
            "IMAP4rev1",
            vec![
                (
                    examine,
                    format!(
                        "* 1 EXISTS\r\n* OK [UIDVALIDITY {}] x\r\n{{tag}} OK [READ-ONLY] done\r\n",
                        row.uid_validity
                    ),
                ),
                (
                    format!("UID SEARCH UID {}", row.uid),
                    "{tag} OK no enumeration\r\n".into(),
                ),
            ],
        )
        .await;
        for _ in 0..2 {
            Reader::Imap(&mut online)
                .run(&shared, &token)
                .await
                .unwrap();
        }
        server.await.unwrap();
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(
            (
                events[0].moved,
                events[0].given_back,
                events[0].pending,
                events[0].unresolved
            ),
            (0, 0, 0, 1)
        );
    }
}
