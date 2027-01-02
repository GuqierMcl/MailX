//! Single-command primitives for the durable move queue. General-purpose copy,
//! deletion and mailbox cleanup retain their separate compatibility retries.
use super::{
    CopyUid, ImapError, MailboxDatum, Response, ResponseCode, ResponseCodeKind, Session,
    contiguous_uid_runs, fetch_identity, nonempty_uid_set, quoted_mailbox,
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    Present {
        deleted: bool,
    },
    Absent,
    /// Inconclusive, with definitive evidence that this UID is obsolete.
    ChangedGeneration,
    Unknown,
}

/// Keep untagged mappings even if the connection closes before completion.
/// Conflicting sources and destinations cannot inherit an original.
pub(crate) struct MoveReplies {
    generation: u32,
    requested: HashSet<u32>,
    pairs: HashMap<u32, u32>,
    claimed: HashMap<u32, u32>,
    invalid: HashSet<u32>,
    malformed: bool,
}

impl MoveReplies {
    pub(crate) fn new(generation: u32, uids: &[u32]) -> Self {
        Self {
            generation,
            requested: uids.iter().copied().collect(),
            pairs: HashMap::new(),
            claimed: HashMap::new(),
            invalid: HashSet::new(),
            malformed: false,
        }
    }

    fn capture(&mut self, receipt: Option<&CopyUid>) {
        let Some(receipt) = receipt else {
            self.malformed = true;
            return;
        };
        if receipt.uid_validity != self.generation {
            self.malformed = true;
            return;
        }
        let mut seen = HashSet::new();
        for &(source, target) in &receipt.pairs {
            if self.claimed.len() >= super::MAX_COPY_UIDS {
                self.malformed = true;
                return;
            }
            if let Some(previous) = self.claimed.insert(target, source)
                && previous != source
            {
                self.invalid.extend([previous, source]);
            }
            if !self.requested.contains(&source) {
                continue;
            }
            if !seen.insert(source) || target == 0 {
                self.invalid.insert(source);
            }
            if let Some(previous) = self.pairs.insert(source, target)
                && previous != target
            {
                self.invalid.insert(source);
            }
        }
    }

    pub(crate) fn target(&self, source: u32) -> Option<u32> {
        if self.malformed || self.invalid.contains(&source) {
            return None;
        }
        self.pairs.get(&source).copied()
    }
}

fn changed(response: &Response<'_>, generation: u32) -> bool {
    matches!(response, Response::Data { outcome, .. } if matches!(outcome.code, Some(ResponseCode::UidValidity(v)) if v!=generation))
}

impl Session {
    #[cfg(test)]
    pub(crate) fn use_contiguous_move_runs(&mut self) {
        self.compound_uid_sets_broken = true;
    }

    pub(crate) fn move_runs(&self, uids: &[u32]) -> Result<Vec<Vec<u32>>, ImapError> {
        let runs = contiguous_uid_runs(uids)?;
        Ok(if self.compound_uid_sets_broken {
            runs
        } else {
            vec![runs.into_iter().flatten().collect()]
        })
    }

    pub(crate) async fn move_once(
        &mut self,
        uids: &[u32],
        target: &str,
        copy: bool,
        receipts: &mut MoveReplies,
    ) -> Result<(), ImapError> {
        let verb = if copy { "COPY" } else { "MOVE" };
        let command = format!(
            "UID {verb} {} {}",
            nonempty_uid_set(uids)?,
            quoted_mailbox(target)?
        );
        self.command_with_receipts::<()>(
            &command,
            |_, _| Ok(None),
            |receipt| receipts.capture(receipt),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn mark_move_deleted_once(&mut self, uid: u32) -> Result<(), ImapError> {
        self.mark_deleted_set(&nonempty_uid_set(&[uid])?).await
    }

    pub(crate) async fn expunge_move_once(&mut self, uid: u32) -> Result<(), ImapError> {
        self.uid_expunge_set(&nonempty_uid_set(&[uid])?).await?;
        Ok(())
    }

    /// An EMAILID narrows new candidates only. An object label may have
    /// existed before UIDNEXT, but still needs an explicit unique match.
    pub(crate) async fn search_move_identity(
        &mut self,
        identity: &crate::mail::compatibility::ProviderIdentity,
        from: Option<u32>,
        generation: u32,
    ) -> Result<Vec<u32>, ImapError> {
        use crate::mail::compatibility::{IdentityCapability as Cap, ProviderIdentity as Id};
        let (query, min) = match (self.identity_capability(), identity, from) {
            (Some(Cap::Gmail), Id::Gmail(id), _) if *id != 0 => {
                (format!("UID SEARCH X-GM-MSGID {id}"), 1)
            }
            (Some(Cap::EmailId), Id::EmailId(id), Some(start))
                if start != 0
                    && (1..=255).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
            {
                (format!("UID SEARCH UID {start}:* EMAILID {id}"), start)
            }
            _ => return Ok(vec![]),
        };
        let mut invalid = false;
        let mut replies = self
            .checked_command(&query, |response, _| {
                invalid |= changed(response, generation);
                Ok(match response {
                    Response::MailboxData(MailboxDatum::Search(values)) => Some(values.clone()),
                    _ => None,
                })
            })
            .await?;
        if invalid
            || replies.len() != 1
            || matches!(self.completion,Some(ResponseCodeKind::UidValidity(v)) if v!=generation)
        {
            return Ok(vec![]);
        }
        Ok(replies
            .pop()
            .unwrap_or_default()
            .into_iter()
            .filter(|uid| *uid >= min)
            .collect())
    }

    /// An explicit empty SEARCH is meaningful. Bare OK, duplicates and a
    /// missing FETCH are inconclusive. Never infer absence from FETCH alone.
    pub(crate) async fn move_presence(
        &mut self,
        uid: u32,
        generation: u32,
    ) -> Result<Presence, ImapError> {
        let set = nonempty_uid_set(&[uid])?;
        let mut changed_generation = false;
        let results = self
            .checked_command(&format!("UID SEARCH UID {set}"), |response, _| {
                changed_generation |= changed(response, generation);
                Ok(match response {
                    Response::MailboxData(MailboxDatum::Search(values)) => Some(values.clone()),
                    _ => None,
                })
            })
            .await?;
        if changed_generation
            || matches!(self.completion,Some(ResponseCodeKind::UidValidity(v)) if v!=generation)
        {
            return Ok(Presence::ChangedGeneration);
        }
        match results.as_slice() {
            [values] if values.is_empty() => return Ok(Presence::Absent),
            [values] if values.as_slice() == [uid] => (),
            _ => return Ok(Presence::Unknown),
        }
        let rows = self
            .checked_command(&format!("UID FETCH {set} (UID FLAGS)"), |response, _| {
                changed_generation |= changed(response, generation);
                match response {
                    Response::Fetch(_, attrs) => fetch_identity(attrs, &[uid]),
                    _ => Ok(None),
                }
            })
            .await?;
        if changed_generation
            || matches!(self.completion,Some(ResponseCodeKind::UidValidity(v)) if v!=generation)
        {
            return Ok(Presence::ChangedGeneration);
        }
        match rows.as_slice() {
            [(_, flags)] => Ok(Presence::Present {
                deleted: flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted")),
            }),
            _ => Ok(Presence::Unknown),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::test_writable_session_with;

    #[tokio::test]
    async fn move_search_bounds_content_but_allows_an_existing_gmail_label() {
        use crate::mail::compatibility::ProviderIdentity::{EmailId, Gmail};
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 OBJECTID",
            vec![(
                "UID SEARCH UID 51:* EMAILID Case_1".into(),
                "* SEARCH 45 52\r\n{tag} OK done\r\n".into(),
            )],
        )
        .await;
        let content = EmailId("Case_1".into());
        assert!(
            session
                .search_move_identity(&content, None, 20)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            session
                .search_move_identity(&content, Some(51), 20)
                .await
                .unwrap(),
            [52]
        );
        server.await.unwrap();
        let (mut session, server) = test_writable_session_with(
            "IMAP4rev1 X-GM-EXT-1",
            vec![(
                "UID SEARCH X-GM-MSGID 123".into(),
                "* SEARCH 45\r\n{tag} OK done\r\n".into(),
            )],
        )
        .await;
        session.compatibility = crate::providers::for_imap_host("imap.gmail.com");
        assert_eq!(
            session
                .search_move_identity(&Gmail(123), Some(51), 20)
                .await
                .unwrap(),
            [45]
        );
        server.await.unwrap();
    }

    #[test]
    fn conflicting_pairs_do_not_overwrite_other_receipts() {
        let mut receipts = MoveReplies::new(5, &[1, 2, 3, 4]);
        receipts.capture(Some(&CopyUid {
            uid_validity: 5,
            pairs: vec![(1, 7), (1, 7), (2, 8), (3, 9), (4, 10), (11, 9)],
        }));
        assert_eq!(
            [1, 2, 3, 4, 11].map(|u| receipts.target(u)),
            [None, Some(8), None, Some(10), None]
        );
        receipts.capture(Some(&CopyUid {
            uid_validity: 8,
            pairs: vec![(2, 9)],
        }));
        assert_eq!(receipts.target(2), None);
    }

    #[tokio::test]
    async fn strict_presence_needs_explicit_enumeration_generation_and_flags() {
        use Presence::*;
        let mut commands = vec![];
        for data in [
            "",
            "* SEARCH\r\n",
            "* SEARCH 2\r\n",
            "* SEARCH 7 7\r\n",
            "* OK [UIDVALIDITY 12] x\r\n* SEARCH\r\n",
        ] {
            commands.push((
                "UID SEARCH UID 7".into(),
                format!("{data}{{tag}} OK done\r\n"),
            ));
        }
        for data in [
            "",
            "* 1 FETCH (UID 7 FLAGS (\\Deleted))\r\n",
            "* 1 FETCH (UID 7 FLAGS ())\r\n",
        ] {
            commands.push((
                "UID SEARCH UID 7".into(),
                "* SEARCH 7\r\n{tag} OK done\r\n".into(),
            ));
            commands.push((
                "UID FETCH 7 (UID FLAGS)".into(),
                format!("{data}{{tag}} OK done\r\n"),
            ));
        }
        let (mut session, server) = test_writable_session_with("IMAP4rev1", commands).await;
        for expected in [
            Unknown,
            Absent,
            Unknown,
            Unknown,
            ChangedGeneration,
            Unknown,
            Present { deleted: true },
            Present { deleted: false },
        ] {
            assert_eq!(session.move_presence(7, 9).await.unwrap(), expected);
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn one_command_retains_partial_replies_on_no_and_never_retries() {
        let (mut session,server)=test_writable_session_with("IMAP4rev1 MOVE UIDPLUS",vec![
            ("UID MOVE 4:7 \"Work\"".into(),"* OK [COPYUID 20 4:5 40:41] part\r\n* OK [COPYUID 20 6 41] conflict\r\n{tag} NO [COPYUID 20 7 50] partial\r\n".into()),
            ("UID COPY 8 \"Work\"".into(),"{tag} OK copied\r\n".into()),
            ("UID STORE 4 +FLAGS.SILENT (\\Deleted)".into(),"{tag} OK done\r\n".into()),
            ("UID EXPUNGE 4".into(),"{tag} OK done\r\n".into()),
        ]).await;
        let uids = [4, 5, 6, 7];
        let mut receipts = MoveReplies::new(20, &uids);
        assert_eq!(
            session.move_once(&uids, "Work", false, &mut receipts).await,
            Err(ImapError::Rejected)
        );
        assert_eq!(
            uids.map(|uid| receipts.target(uid)),
            [Some(40), None, None, Some(50)]
        );
        let mut empty = MoveReplies::new(20, &[8]);
        session
            .move_once(&[8], "Work", true, &mut empty)
            .await
            .unwrap();
        assert_eq!(empty.target(8), None);
        session.mark_move_deleted_once(4).await.unwrap();
        session.expunge_move_once(4).await.unwrap();
        session.compound_uid_sets_broken = true;
        assert_eq!(
            session.move_runs(&[7, 4, 5]).unwrap(),
            [vec![4, 5], vec![7]]
        );
        server.await.unwrap();
    }
    #[test]
    fn copyuid_sets_pair_in_order_and_refuse_mismatched_or_huge_sets() {
        use async_imap::imap_proto::rfc4315::UidSetMember::{Uid, UidRange};
        // A range may be written high end first; it still covers the same UIDs.
        let backwards = std::ops::RangeInclusive::new(42, 40);
        let copy = CopyUid::parse(20, &[Uid(4), UidRange(7..=8)], &[UidRange(backwards)]).unwrap();
        assert_eq!(copy.pairs, [(4, 40), (7, 41), (8, 42)]);
        assert_eq!(copy.destination(7), Some(41));
        assert!(CopyUid::parse(20, &[Uid(4)], &[UidRange(40..=41)]).is_none());
        assert!(CopyUid::parse(20, &[UidRange(1..=u32::MAX)], &[UidRange(1..=u32::MAX)]).is_none());
    }
}
