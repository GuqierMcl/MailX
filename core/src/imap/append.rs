//! Saving an accepted message into its frozen destination mailbox.

use async_imap::imap_proto::{
    AttributeValue, MessageSection, RequestId, Response, ResponseCode, SectionPath, Status,
    rfc4315::UidSetMember,
};
use chrono::{DateTime, Utc};
use tokio::io::AsyncWriteExt;

use super::{
    ImapError, Session, flags_notification, policy, quoted_mailbox, read_failure, step, uid_set,
};
use crate::diagnostics::ImapSearchKind;

type AppendUid = (u32, u32);

pub(crate) enum SentCopySearch {
    Missing,
    Found(Option<AppendUid>),
}

enum AppendReply {
    Continue,
    Done(Option<AppendUid>),
}

impl Session {
    /// A previous attempt can have committed even if the connection was lost.
    /// Only a completed search of the frozen mailbox can authorize another APPEND.
    pub(crate) async fn find_sent_copy(
        &mut self,
        mut info: super::MailboxInfo,
        message_id: &str,
    ) -> Result<SentCopySearch, ImapError> {
        if message_id.is_empty() || !message_id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ImapError::Rejected);
        }
        let quoted = message_id.replace('\\', "\\\\").replace('"', "\\\"");
        let query = format!("UID SEARCH HEADER Message-ID \"{quoted}\"");
        let found = self
            .search(&query, Some(&mut info), None, ImapSearchKind::SentCopy)
            .await?;
        let exact = self
            .exact_copy_uids(&found, info.uid_validity, message_id)
            .await?;
        if !exact.is_empty() {
            // Multiple matching copies still mean the write succeeded.
            // Only a unique result can identify a particular remote row.
            return Ok(SentCopySearch::Found(
                (exact.len() == 1 && info.uid_validity != 0).then(|| (info.uid_validity, exact[0])),
            ));
        }
        Ok(SentCopySearch::Missing)
    }

    pub(crate) async fn append_sent_copy(
        &mut self,
        mailbox: &str,
        accepted_at: DateTime<Utc>,
        mime: &[u8],
    ) -> Result<Option<AppendUid>, ImapError> {
        self.append_with_flags(mailbox, accepted_at, "(\\Seen)", mime)
            .await
    }

    /// Saves a local draft into the server Drafts folder with the `\Draft`
    /// flag, so other mail clients can see and continue it.
    pub(crate) async fn append_draft_copy(
        &mut self,
        mailbox: &str,
        updated_at: DateTime<Utc>,
        mime: &[u8],
    ) -> Result<Option<AppendUid>, ImapError> {
        self.append_with_flags(mailbox, updated_at, "(\\Draft \\Seen)", mime)
            .await
    }

    async fn append_with_flags(
        &mut self,
        mailbox: &str,
        at: DateTime<Utc>,
        flags: &str,
        mime: &[u8],
    ) -> Result<Option<AppendUid>, ImapError> {
        let target = quoted_mailbox(mailbox)?;
        // IMAP literal lengths are unsigned 32-bit numbers. Servers may set
        // a lower global APPENDLIMIT or enforce a per-mailbox limit themselves.
        let len = u32::try_from(mime.len()).map_err(|_| ImapError::TooLarge)?;
        let limit = self
            .capabilities
            .iter()
            .filter_map(|cap| cap.strip_prefix("APPENDLIMIT="))
            .filter_map(|value| value.parse::<u64>().ok())
            .min();
        if limit.is_some_and(|limit| u64::from(len) > limit) {
            return Err(ImapError::TooLarge);
        }
        let non_sync = limit.is_some()
            && !self.supports("APPENDLIMIT")
            && (self.supports("LITERAL+") || (len <= 4096 && self.supports("LITERAL-")));
        let marker = if non_sync { "+" } else { "" };
        let date = at.format("%d-%b-%Y %H:%M:%S +0000");
        let command = format!("APPEND {target} {flags} \"{date}\" {{{len}{marker}}}");
        let tag = step(self.inner.run_command(command)).await?;
        if !non_sync && !matches!(self.append_reply(&tag).await?, AppendReply::Continue) {
            return Err(ImapError::Protocol(
                "APPEND completed before literal".into(),
            ));
        }
        // Bound stalled writes while allowing large snapshots to keep making progress.
        let stream = self.inner.get_mut();
        for chunk in mime.chunks(16 * 1024).chain(std::iter::once(&b"\r\n"[..])) {
            step(async {
                stream
                    .write_all(chunk)
                    .await
                    .map_err(|_| ImapError::Protocol("APPEND write interrupted".into()))
            })
            .await?;
        }
        step(async {
            stream
                .flush()
                .await
                .map_err(|_| ImapError::Protocol("APPEND write interrupted".into()))
        })
        .await?;
        match self.append_reply(&tag).await? {
            AppendReply::Done(uid) => Ok(uid),
            AppendReply::Continue => {
                Err(ImapError::Protocol("unexpected APPEND continuation".into()))
            }
        }
    }

    /// Removes the server copy of a mirrored draft.
    ///
    /// When the recorded UIDVALIDITY still matches, the recorded UID is only
    /// trusted after its `Message-ID` header confirms it still holds our copy;
    /// a UIDVALIDITY match alone can belong to an unrelated draft after an
    /// account, mailbox source or Drafts mapping change. Otherwise the exact
    /// Message-ID is searched, so a copy from an earlier generation still goes.
    ///
    /// A plain `EXPUNGE` is never sent: it would also remove what other clients
    /// marked `\Deleted` in the Drafts folder. A server without `UIDPLUS` only
    /// gets the copy flagged `\Deleted`, left for the server or another client
    /// to expunge.
    pub(crate) async fn delete_draft_copy(
        &mut self,
        mailbox: &str,
        message_id: &str,
        uid: Option<(u32, u32)>,
    ) -> Result<usize, ImapError> {
        if message_id.is_empty() || !message_id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ImapError::Rejected);
        }
        let selected = self.select(mailbox).await?;
        let mut info = super::MailboxInfo {
            uid_validity: selected.uid_validity,
            uid_next: None,
            exists: selected.exists,
            highest_modseq: None,
        };
        let mut uids = Vec::new();
        if let Some((validity, id)) = uid
            && validity != 0
            && validity == selected.uid_validity
            && id > 0
        {
            uids = self
                .exact_copy_uids(&[id], info.uid_validity, message_id)
                .await?;
        }
        if uids.is_empty() {
            let quoted = message_id.replace('\\', "\\\\").replace('"', "\\\"");
            let query = format!("UID SEARCH HEADER Message-ID \"{quoted}\"");
            let found = self
                .search(&query, Some(&mut info), None, ImapSearchKind::SentCopy)
                .await?;
            uids = self
                .exact_copy_uids(&found, info.uid_validity, message_id)
                .await?;
        }
        if uids.is_empty() {
            return Ok(0);
        }
        self.mark_deleted(&uids).await?;
        if self.supports("UIDPLUS") {
            self.uid_expunge(&uids).await?;
        }
        Ok(uids.len())
    }

    /// HEADER searches are case-insensitive substring matches. Fetch only the
    /// identity header; an incomplete response cannot authorize another write.
    async fn exact_copy_uids(
        &mut self,
        found: &[u32],
        validity: u32,
        message_id: &str,
    ) -> Result<Vec<u32>, ImapError> {
        if found.is_empty() {
            return Ok(Vec::new());
        }
        if found.len() > super::esearch::MAX_COPY_CANDIDATES {
            return Err(ImapError::Protocol(
                "too many APPEND search candidates".into(),
            ));
        }
        let query = format!(
            "UID FETCH {} (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.4096>)",
            uid_set(found)
        );
        let mut evidence = std::collections::HashMap::new();
        let mut changed = false;
        self.checked_command::<()>(&query, |response, _| {
            if let Response::Data { outcome, .. } = response
                && let Some(ResponseCode::UidValidity(v)) = outcome.code
            {
                changed |= v != validity;
            }
            if let Response::Fetch(_, fields) = response
                && !flags_notification(fields)
            {
                let uid = fields.iter().find_map(|f| {
                    if let AttributeValue::Uid(uid) = f {
                        Some(*uid)
                    } else {
                        None
                    }
                });
                if let Some(uid) = uid
                    && found.contains(&uid)
                {
                    let header = fields
                        .iter()
                        .find_map(|f| match f {
                            AttributeValue::BodySection {
                                section: Some(SectionPath::Full(MessageSection::Header)),
                                index: Some(0) | None,
                                data: Some(bytes),
                            } => Some(bytes.as_ref()),
                            _ => None,
                        })
                        .ok_or_else(incomplete_search)?;
                    if evidence
                        .insert(uid, exact_id(header, message_id)?)
                        .is_some()
                    {
                        return Err(incomplete_search());
                    }
                }
            }
            Ok(None)
        })
        .await
        .map_err(|e| {
            if matches!(e, ImapError::Mailbox(_)) {
                incomplete_search()
            } else {
                e
            }
        })?;
        if changed
            || matches!(self.completion, Some(super::ResponseCodeKind::UidValidity(v)) if v != validity)
            || evidence.len() != found.len()
        {
            return Err(incomplete_search());
        }
        Ok(evidence
            .into_iter()
            .filter_map(|(uid, matched)| matched.then_some(uid))
            .collect())
    }

    async fn append_reply(&mut self, tag: &RequestId) -> Result<AppendReply, ImapError> {
        step(async {
            loop {
                let data = self
                    .inner
                    .read_response()
                    .await
                    .map_err(|e| read_failure("APPEND", &e))?
                    .ok_or_else(|| ImapError::Protocol("APPEND connection closed".into()))?;
                let response = data.parsed();
                if policy::response(response) {
                    return Err(ImapError::ProviderPolicy);
                }
                match response {
                    Response::Continue(_) => return Ok(AppendReply::Continue),
                    Response::Done {
                        tag: done,
                        status,
                        outcome,
                    } if done == tag => {
                        if *status != Status::Ok {
                            return Err(append_rejection(outcome));
                        }
                        let uid = match &outcome.code {
                            Some(ResponseCode::AppendUid(validity, set)) => match set.as_slice() {
                                [UidSetMember::Uid(uid)] if *uid != 0 && *validity != 0 => {
                                    Some((*validity, *uid))
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        return Ok(AppendReply::Done(uid));
                    }
                    Response::Done { .. }
                    | Response::Data {
                        status: Status::Bye,
                        ..
                    } => return Err(ImapError::Protocol("unexpected APPEND completion".into())),
                    _ => {}
                }
            }
        })
        .await
    }
}

fn incomplete_search() -> ImapError {
    ImapError::Protocol("inconclusive APPEND identity search".into())
}

fn exact_id(header: &[u8], expected: &str) -> Result<bool, ImapError> {
    if header.len() > 4096 || !header.ends_with(b"\r\n\r\n") {
        return Err(incomplete_search());
    }
    let message = mail_parser::MessageParser::default()
        .parse_headers(header)
        .ok_or_else(incomplete_search)?;
    let mut values = message
        .headers_raw()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Message-ID"));
    let (_, value) = values.next().ok_or_else(incomplete_search)?;
    let value = value.trim();
    // MailX writes a single bracketed ID. A malformed, repeated or
    // decorated field is ambiguous: do not mark it written or append again.
    let id = value
        .strip_prefix('<')
        .and_then(|id| id.strip_suffix('>'))
        .ok_or_else(incomplete_search)?;
    if values.next().is_some()
        || id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
    {
        return Err(incomplete_search());
    }
    Ok(value == expected)
}

fn append_rejection(outcome: &async_imap::imap_proto::Outcome<'_>) -> ImapError {
    // imap-proto leaves unrecognized bracketed extension codes in the text.
    // Compare only the first code and never persist or log the accompanying text.
    let extension = outcome.information.as_deref().and_then(|text| {
        text.strip_prefix('[')
            .and_then(|text| text.split_once(']'))
            .map(|(code, _)| code)
    });
    if matches!(
        outcome.code,
        Some(ResponseCode::TryCreate | ResponseCode::ReadOnly)
    ) || extension.is_some_and(|code| code.eq_ignore_ascii_case("NONEXISTENT"))
    {
        ImapError::Mailbox("APPEND target unavailable".into())
    } else if extension.is_some_and(|code| code.eq_ignore_ascii_case("TOOBIG")) {
        ImapError::TooLarge
    } else if extension.is_some_and(|code| {
        code.eq_ignore_ascii_case("UNAVAILABLE") || code.eq_ignore_ascii_case("INUSE")
    }) {
        ImapError::Protocol("APPEND temporarily unavailable".into())
    } else {
        ImapError::Rejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap::{TestPeer, peer::scripted_copy_session as scripted_session};

    const ID: &str = "<123@example.test>";
    const CONTENT: &[u8] = b"Message-ID: <123@example.test>\r\n\r\ncontent\r\n";

    impl Session {
        async fn write_sent_copy(
            &mut self,
            mailbox: &str,
            id: &str,
            at: DateTime<Utc>,
            mime: &[u8],
            retry: bool,
        ) -> Result<Option<AppendUid>, ImapError> {
            if retry {
                let info = self.examine(mailbox).await?;
                if let SentCopySearch::Found(uid) = self.find_sent_copy(info, id).await? {
                    return Ok(uid);
                }
            }
            self.append_sent_copy(mailbox, at, mime).await
        }
    }

    fn timestamp() -> DateTime<Utc> {
        "2026-12-02T03:04:05Z".parse().unwrap()
    }

    #[tokio::test]
    async fn append_literal_and_uidplus_use_exact_snapshot_date_and_flags() {
        for (capability, plus) in [
            ("IMAP4rev1", ""),
            ("IMAP4rev1 LITERAL+", ""),
            ("IMAP4rev1 LITERAL+ APPENDLIMIT=4096", "+"),
            ("IMAP4rev1 LITERAL- APPENDLIMIT=4096", "+"),
            ("IMAP4rev2 APPENDLIMIT=4096", ""),
        ] {
            let (mut session, peer) = scripted_session(capability, move |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, format!(
                    "APPEND \"folder\\\"name\" (\\Seen) \"02-Dec-2026 03:04:05 +0000\" {{{}{plus}}}",
                    CONTENT.len()
                ));
                if plus.is_empty() {
                    // Unsolicited mailbox data can precede the continuation.
                    peer.send("* 1 EXISTS\r\n+ send literal\r\n").await;
                }
                peer.expect_literal(CONTENT).await;
                peer.send(&format!("{tag} OK [APPENDUID 9 12] saved\r\n")).await;
            }).await;
            let result = session
                .write_sent_copy("folder\"name", ID, timestamp(), CONTENT, false)
                .await
                .unwrap();
            assert_eq!(result, Some((9, 12)));
            peer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn append_draft_copy_marks_the_message_as_a_seen_draft() {
        let (mut session, peer) = scripted_session("IMAP4rev1", |mut peer| async move {
            let (tag, cmd) = peer.line().await.unwrap();
            assert_eq!(
                cmd,
                format!(
                    "APPEND \"Drafts\" (\\Draft \\Seen) \"02-Dec-2026 03:04:05 +0000\" {{{}}}",
                    CONTENT.len()
                )
            );
            peer.send("+ ready\r\n").await;
            peer.expect_literal(CONTENT).await;
            peer.send(&format!("{tag} OK [APPENDUID 9 12] saved\r\n"))
                .await;
        })
        .await;
        assert_eq!(
            session
                .append_draft_copy("Drafts", timestamp(), CONTENT)
                .await
                .unwrap(),
            Some((9, 12))
        );
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn delete_draft_copy_verifies_the_recorded_uid_and_expunges_only_it() {
        let (mut session, peer) =
            scripted_session("IMAP4rev1 UIDPLUS", |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, "SELECT \"Drafts\"");
                peer.send(&format!(
                    "* 5 EXISTS\r\n* OK [UIDVALIDITY 9] UIDs valid\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                ))
                .await;
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(
                    cmd,
                    "UID FETCH 12 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.4096>)"
                );
                let header = "Message-ID: <draft@example.test>\r\n\r\n";
                peer.send(&format!(
                    "* 1 FETCH (UID 12 BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{header})\r\n{tag} OK fetched\r\n",
                    header.len()
                ))
                .await;
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, "UID STORE 12 +FLAGS.SILENT (\\Deleted)");
                peer.send(&format!("{tag} OK stored\r\n")).await;
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, "UID EXPUNGE 12");
                peer.send(&format!("{tag} OK expunged\r\n")).await;
                peer.logout().await;
            })
            .await;
        assert_eq!(
            session
                .delete_draft_copy("Drafts", "<draft@example.test>", Some((9, 12)))
                .await
                .unwrap(),
            1
        );
        session.logout().await.unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn delete_draft_copy_without_uidplus_never_sends_bare_expunge() {
        let (mut session, peer) = scripted_session("IMAP4rev1", |mut peer| async move {
            let (tag, cmd) = peer.line().await.unwrap();
            assert_eq!(cmd, "SELECT \"Drafts\"");
            peer.send(&format!(
                "* 5 EXISTS\r\n* OK [UIDVALIDITY 9] UIDs valid\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
            ))
            .await;
            let (tag, cmd) = peer.line().await.unwrap();
            assert_eq!(
                cmd,
                "UID FETCH 12 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.4096>)"
            );
            let header = "Message-ID: <draft@example.test>\r\n\r\n";
            peer.send(&format!(
                "* 1 FETCH (UID 12 BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{header})\r\n{tag} OK fetched\r\n",
                header.len()
            ))
            .await;
            let (tag, cmd) = peer.line().await.unwrap();
            assert_eq!(cmd, "UID STORE 12 +FLAGS.SILENT (\\Deleted)");
            peer.send(&format!("{tag} OK stored\r\n")).await;
            // No EXPUNGE follows: the next command is the client's LOGOUT.
            peer.logout().await;
        })
        .await;
        assert_eq!(
            session
                .delete_draft_copy("Drafts", "<draft@example.test>", Some((9, 12)))
                .await
                .unwrap(),
            1
        );
        session.logout().await.unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn delete_draft_copy_ignores_a_recorded_uid_holding_another_message() {
        let (mut session, peer) =
            scripted_session("IMAP4rev1 UIDPLUS", |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, "SELECT \"Drafts\"");
                peer.send(&format!(
                    "* 5 EXISTS\r\n* OK [UIDVALIDITY 9] UIDs valid\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                ))
                .await;
                // The recorded UID now holds an unrelated message.
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(
                    cmd,
                    "UID FETCH 12 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.4096>)"
                );
                let other = "Message-ID: <unrelated@example.test>\r\n\r\n";
                peer.send(&format!(
                    "* 1 FETCH (UID 12 BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{other})\r\n{tag} OK fetched\r\n",
                    other.len()
                ))
                .await;
                // Falls back to an exact Message-ID search instead of deleting UID 12.
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(
                    cmd,
                    "UID SEARCH HEADER Message-ID \"<draft@example.test>\""
                );
                peer.send(&format!("* SEARCH\r\n{tag} OK search complete\r\n"))
                    .await;
                peer.logout().await;
            })
            .await;
        assert_eq!(
            session
                .delete_draft_copy("Drafts", "<draft@example.test>", Some((9, 12)))
                .await
                .unwrap(),
            0
        );
        session.logout().await.unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn delete_draft_copy_without_a_match_does_not_store_or_expunge() {
        let (mut session, peer) =
            scripted_session("IMAP4rev1 UIDPLUS", |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(cmd, "SELECT \"Drafts\"");
                peer.send(&format!(
                    "* 0 EXISTS\r\n* OK [UIDVALIDITY 3] UIDs valid\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                ))
                .await;
                let (tag, cmd) = peer.line().await.unwrap();
                assert_eq!(
                    cmd,
                    "UID SEARCH HEADER Message-ID \"<mailx-draft-gone@mailx.local>\""
                );
                peer.send(&format!("* SEARCH\r\n{tag} OK search complete\r\n"))
                    .await;
                peer.logout().await;
            })
            .await;
        assert_eq!(
            session
                .delete_draft_copy("Drafts", "<mailx-draft-gone@mailx.local>", None)
                .await
                .unwrap(),
            0
        );
        session.logout().await.unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn mailbox_specific_appendlimit_can_refuse_before_receiving_the_literal() {
        let (mut session, peer) =
            scripted_session("IMAP4rev1 LITERAL+ APPENDLIMIT", |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert!(cmd.ends_with(&format!("{{{}}}", CONTENT.len())));
                peer.send(&format!("{tag} NO [TOOBIG] exceeds mailbox limit\r\n"))
                    .await;
                peer.logout().await; // The next client line must be LOGOUT.
            })
            .await;
        assert_eq!(
            session
                .append_sent_copy("Sent", timestamp(), CONTENT)
                .await
                .unwrap_err(),
            ImapError::TooLarge
        );
        session.logout().await.unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn rev2_esearch_checks_tag_and_expands_uid_ranges_before_deduplication() {
        for tagged in [true, false] {
            let (mut session, peer) = scripted_session("IMAP4rev2", move |mut peer| async move {
                peer.examine().await;
                let tag = peer.expect("UID SEARCH HEADER Message-ID").await;
                let correlator = if tagged { format!(" (TAG \"{tag}\")") } else { String::new() };
                peer.send(&format!("* ESEARCH{correlator} UID COUNT 3 ALL 42:41,47\r\n{tag} OK done\r\n")).await;
                let (tag, cmd) = peer.line().await.unwrap();
                assert!(cmd.starts_with("UID FETCH 41:42,47 "));
                for (uid,id) in [(41, "<other@a.example>"), (42, ID), (47, "<other@b.example>")] {
                    let header = format!("Message-ID: {id}\r\n\r\n");
                    peer.send(&format!("* 1 FETCH (UID {uid} BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{header})\r\n",header.len())).await;
                }
                peer.send(&format!("{tag} OK complete\r\n")).await;
                peer.logout().await;
            }).await;
            assert_eq!(
                session
                    .write_sent_copy("Sent", ID, timestamp(), CONTENT, true)
                    .await
                    .unwrap(),
                Some((7, 42))
            );
            session.logout().await.unwrap();
            peer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn only_complete_uid_esearch_can_authorize_another_append() {
        for (reply, append) in [
            ("(TAG \"tag\") UID", true),
            ("UID COUNT 0", true),
            ("(TAG \"wrong\") UID COUNT 0", false),
            ("ALL 42", false),
            ("UID ALL 1:4294967295", false),
            ("UID COUNT 1", false),
        ] {
            let (mut session, peer) = scripted_session("IMAP4rev2", move |mut peer| async move {
                peer.examine().await;
                let tag = peer.expect("UID SEARCH HEADER Message-ID").await;
                let result = reply.replace("\"tag\"", &format!("\"{tag}\""));
                peer.send(&format!("* ESEARCH {result}\r\n{tag} OK done\r\n"))
                    .await;
                if append {
                    let (tag, cmd) = peer.line().await.unwrap();
                    assert!(
                        cmd.starts_with("APPEND ")
                            && cmd.ends_with(&format!("{{{}}}", CONTENT.len()))
                    );
                    peer.send("+ ready\r\n").await;
                    peer.expect_literal(CONTENT).await;
                    peer.send(&format!("{tag} OK saved\r\n")).await;
                } else {
                    assert!(
                        peer.line().await.is_none(),
                        "ambiguous search must stop the write"
                    );
                }
            })
            .await;
            assert_eq!(
                session
                    .write_sent_copy("Sent", ID, timestamp(), CONTENT, true)
                    .await
                    .is_ok(),
                append
            );
            drop(session);
            peer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn literal_minus_uses_continuation_above_4096() {
        let content = vec![b'x'; 4097];
        let expected = content.clone();
        let (mut session, peer) = scripted_session(
            "IMAP4rev1 LITERAL- APPENDLIMIT=5000",
            move |mut peer| async move {
                let (tag, cmd) = peer.line().await.unwrap();
                assert!(cmd.ends_with("{4097}"));
                peer.send("+ continue\r\n").await;
                peer.expect_literal(&expected).await;
                peer.send(&format!("{tag} OK saved\r\n")).await;
            },
        )
        .await;
        assert_eq!(
            session
                .write_sent_copy("Sent", ID, timestamp(), &content, false)
                .await
                .unwrap(),
            None
        );
        peer.await.unwrap();
    }

    async fn answer_search(peer: &mut TestPeer, result: &str) {
        peer.examine().await;
        let (tag, cmd) = peer.line().await.unwrap();
        assert_eq!(cmd, format!("UID SEARCH HEADER Message-ID \"{ID}\""));
        peer.send(&format!("{result}{tag} OK search complete\r\n"))
            .await;
    }

    async fn answer_id(peer: &mut TestPeer, id_header: &str) {
        let (tag, cmd) = peer.line().await.unwrap();
        assert_eq!(
            cmd,
            "UID FETCH 42 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.4096>)"
        );
        let header = format!("Message-ID: {id_header}\r\n\r\n");
        peer.send(&format!("* 1 FETCH (UID 42 BODY[HEADER.FIELDS (MESSAGE-ID)]<0> {{{}}}\r\n{header})\r\n{tag} OK fetched\r\n", header.len())).await;
    }

    #[tokio::test]
    async fn retry_search_finds_copy_after_lost_append_reply() {
        let (mut session, first) = scripted_session(
            "IMAP4rev1 LITERAL+ APPENDLIMIT=4096",
            |mut peer| async move {
                peer.expect("APPEND").await;
                peer.expect_literal(CONTENT).await;
            },
        )
        .await;
        assert!(matches!(
            session
                .write_sent_copy("Sent", ID, timestamp(), CONTENT, false)
                .await,
            Err(ImapError::Protocol(_))
        ));
        first.await.unwrap();
        let (mut session, retry) = scripted_session("IMAP4rev1", |mut peer| async move {
            answer_search(&mut peer, "* SEARCH 42\r\n").await;
            answer_id(&mut peer, ID).await;
            peer.logout().await;
        })
        .await;
        assert_eq!(
            session
                .write_sent_copy("Sent", ID, timestamp(), CONTENT, true)
                .await
                .unwrap(),
            Some((7, 42))
        );
        session.logout().await.unwrap();
        retry.await.unwrap();
    }

    #[tokio::test]
    async fn retry_confirms_exact_identity_and_leaves_inconclusive_hits_alone() {
        for (value, append) in [
            ("<123@EXAMPLE.TEST>", true),
            ("<other@example.test> (<123@example.test>)", false),
        ] {
            let (mut session, retry) = scripted_session(
                "IMAP4rev1 LITERAL+ APPENDLIMIT=4096",
                move |mut peer| async move {
                    answer_search(&mut peer, "* SEARCH 42\r\n").await;
                    answer_id(&mut peer, value).await;
                    if append {
                        let tag = peer.expect("APPEND").await;
                        peer.expect_literal(CONTENT).await;
                        peer.send(&format!("{tag} OK done\r\n")).await;
                    }
                    peer.logout().await;
                },
            )
            .await;
            let result = session
                .write_sent_copy("Sent", ID, timestamp(), CONTENT, true)
                .await;
            if append {
                assert_eq!(result.unwrap(), None);
            } else {
                assert!(matches!(result, Err(ImapError::Protocol(_))));
            }
            session.logout().await.unwrap();
            retry.await.unwrap();
        }
    }

    #[tokio::test]
    async fn retry_requires_completed_enumeration_before_appending_again() {
        for (answer, append) in [("", false), ("* SEARCH\r\n", true)] {
            let (mut session, retry) = scripted_session(
                "IMAP4rev1 LITERAL+ APPENDLIMIT=4096",
                move |mut peer| async move {
                    answer_search(&mut peer, answer).await;
                    if append {
                        let tag = peer.expect("APPEND").await;
                        peer.expect_literal(CONTENT).await;
                        peer.send(&format!("{tag} OK done\r\n")).await;
                    }
                    peer.logout().await;
                },
            )
            .await;
            assert_eq!(
                session
                    .write_sent_copy("Sent", ID, timestamp(), CONTENT, true)
                    .await
                    .is_ok(),
                append
            );
            session.logout().await.unwrap();
            retry.await.unwrap();
        }
    }

    #[tokio::test]
    async fn size_limit_and_rejected_continuation_do_not_transmit_message_bytes() {
        let (mut session, limited) =
            scripted_session("IMAP4rev1 APPENDLIMIT=10", |mut peer| async move {
                peer.logout().await;
            })
            .await;
        assert_eq!(
            session
                .write_sent_copy("Sent", ID, timestamp(), CONTENT, false)
                .await
                .unwrap_err(),
            ImapError::TooLarge
        );
        session.logout().await.unwrap();
        limited.await.unwrap();
        for (code, error) in [
            ("TOOBIG", ImapError::TooLarge),
            (
                "TRYCREATE",
                ImapError::Mailbox("APPEND target unavailable".into()),
            ),
            (
                "UNAVAILABLE",
                ImapError::Protocol("APPEND temporarily unavailable".into()),
            ),
            ("NOPERM", ImapError::Rejected),
        ] {
            let (mut session, rejected) =
                scripted_session("IMAP4rev1", move |mut peer| async move {
                    let tag = peer.expect("APPEND").await;
                    peer.send(&format!("{tag} NO [{code}] private server text\r\n"))
                        .await;
                    peer.logout().await;
                })
                .await;
            assert_eq!(
                session
                    .write_sent_copy("Sent", ID, timestamp(), CONTENT, false)
                    .await
                    .unwrap_err(),
                error
            );
            session.logout().await.unwrap();
            rejected.await.unwrap();
        }
    }
}
