//! Optional protocol evidence. A broken extension affects one sync round only.
use super::{AttributeValue, ImapError, Session};
use crate::mail::compatibility::{IdentityCapability, ProviderIdentity};

pub(super) fn attribute(cap: IdentityCapability) -> &'static str {
    match cap {
        IdentityCapability::Gmail => " X-GM-MSGID",
        IdentityCapability::EmailId => " EMAILID",
    }
}

pub(super) fn extract(
    cap: IdentityCapability,
    attrs: &[AttributeValue<'_>],
) -> Option<ProviderIdentity> {
    let mut found = None;
    for attr in attrs {
        let value = match (cap, attr) {
            (IdentityCapability::Gmail, AttributeValue::GmailMsgId(id)) if *id != 0 => {
                ProviderIdentity::Gmail(*id)
            }
            (IdentityCapability::EmailId, AttributeValue::EmailId(id))
                if (1..=255).contains(&id.len())
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
            {
                ProviderIdentity::EmailId(id.to_string())
            }
            (IdentityCapability::Gmail, AttributeValue::GmailMsgId(_))
            | (IdentityCapability::EmailId, AttributeValue::EmailId(_)) => return None,
            _ => continue,
        };
        if found.replace(value).is_some() {
            return None;
        }
    }
    found
}

impl Session {
    pub(crate) fn identity_capability(&self) -> Option<IdentityCapability> {
        if self.identity_disabled {
            return None;
        }
        self.compatibility
            .message_identity_capability(&self.capabilities)
    }

    pub(super) fn disable_broken_identity(&mut self, error: &ImapError) -> bool {
        if matches!(
            error,
            ImapError::Rejected | ImapError::Mailbox(_) | ImapError::Protocol(_)
        ) {
            self.identity_disabled = true;
            return true;
        }
        false
    }

    /// A best-effort repair only. Do not issue a fallback header/body fetch.
    pub(crate) async fn fetch_provider_ids(
        &mut self,
        uids: &[u32],
    ) -> Result<Vec<(u32, ProviderIdentity)>, ImapError> {
        let Some(cap) = self.identity_capability() else {
            return Ok(vec![]);
        };
        let mut output = Vec::new();
        for chunk in uids.chunks(64) {
            let runs = if self.compound_uid_sets_broken {
                super::contiguous_uid_runs(chunk)?
            } else {
                vec![chunk.to_vec()]
            };
            for run in runs {
                let query = format!(
                    "UID FETCH {} (UID{})",
                    super::nonempty_uid_set(&run)?,
                    attribute(cap)
                );
                let mut seen = std::collections::HashSet::new();
                let result = self
                    .checked_command(&query, |response, _| {
                        let super::Response::Fetch(_, attrs) = response else {
                            return Ok(None);
                        };
                        let Some(id) = extract(cap, attrs) else {
                            return Ok(None);
                        };
                        let mut ids = attrs.iter().filter_map(|a| {
                            if let AttributeValue::Uid(uid) = a {
                                Some(*uid)
                            } else {
                                None
                            }
                        });
                        let Some(uid) = ids.next().filter(|uid| run.contains(uid)) else {
                            return Ok(None);
                        };
                        if ids.next().is_some() || !seen.insert(uid) {
                            return Err(ImapError::Mailbox("ambiguous UID".into()));
                        }
                        Ok(Some((uid, id)))
                    })
                    .await;
                match result {
                    Ok(rows) => output.extend(rows),
                    Err(error) => {
                        if self.disable_broken_identity(&error) && error.session_usable() {
                            return Ok(vec![]);
                        }
                        return Err(error);
                    }
                }
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::writable_session_with;
    use super::*;

    fn header(uid: u32, attr: &str) -> String {
        let bytes = "X-GM-MSGID: 19\r\nEMAILID: forged\r\n\r\n";
        format!(
            "* 1 FETCH (UID {uid} FLAGS () {attr}BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{bytes})\r\n",
            bytes.len()
        )
    }

    #[tokio::test]
    async fn only_requested_attributes_supply_identity() {
        let reply = format!(
            "{}{}{}{}{{tag}} OK done\r\n",
            header(1, "EMAILID (Case_1) "),
            header(2, "EMAILID (bad.value) "),
            header(3, ""),
            header(4, "EMAILID (case_1) ")
        );
        let (mut session, server) =
            writable_session_with("IMAP4rev1 OBJECTID", vec![("UID FETCH 1:4".into(), reply)])
                .await;
        let headers = session.fetch_headers(&[1, 2, 3, 4]).await.unwrap();
        assert_eq!(headers.len(), 4);
        for (h, want) in headers
            .iter()
            .zip([Some("Case_1"), None, None, Some("case_1")])
        {
            let record =
                crate::sync::headers::parse_header(h, chrono::Utc::now(), session.compatibility());
            assert!(record.provider_identity == want.map(|s| ProviderIdentity::EmailId(s.into())));
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejection_and_bad_batch_retry_plain_once_and_next_round_recovers() {
        let prefix = "UID FETCH 1 (UID FLAGS INTERNALDATE RFC822.SIZE";
        for bad in [
            "{tag} BAD unsupported\r\n",
            "* 1 FETCH (UID 1 FLAGS () EMAILID (id) RFC822.SIZE 4)\r\n{tag} OK done\r\n",
        ] {
            let plain = (
                format!("{prefix} BODY.PEEK"),
                format!("{}{{tag}} OK done\r\n", header(1, "")),
            );
            let (mut session, server) = writable_session_with(
                "IMAP4rev1 OBJECTID",
                vec![
                    (format!("{prefix} EMAILID"), bad.into()),
                    plain.clone(),
                    plain,
                ],
            )
            .await;
            for _ in 0..2 {
                assert!(
                    session.fetch_headers(&[1]).await.unwrap()[0]
                        .provider_identity
                        .is_none()
                );
            }
            assert!(session.identity_disabled);
            server.await.unwrap();
        }
        let reply = "* 1 FETCH (UID 1 EMAILID (abc))\r\n* 9 FETCH (UID 19 EMAILID (other))\r\n{tag} OK done\r\n";
        let (mut session, server) = writable_session_with(
            "IMAP4rev1 OBJECTID",
            vec![
                ("UID FETCH 1:2 (UID EMAILID)".into(), reply.into()),
                (
                    "UID FETCH 3 (UID EMAILID)".into(),
                    "{tag} NO unsupported\r\n".into(),
                ),
            ],
        )
        .await;
        assert!(
            session.fetch_provider_ids(&[1, 2]).await.unwrap()
                == vec![(1, ProviderIdentity::EmailId("abc".into()))]
        );
        assert!(session.fetch_provider_ids(&[3]).await.unwrap().is_empty());
        assert!(session.fetch_provider_ids(&[4]).await.unwrap().is_empty());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn large_gmail_id_and_transport_failure_are_distinct() {
        let reply = format!(
            "{}{{tag}} OK done\r\n",
            header(1, "X-GM-MSGID 18446744073709551615 ")
        );
        let (mut session, server) = writable_session_with(
            "IMAP4rev1 X-GM-EXT-1",
            vec![
                ("UID FETCH 1".into(), reply),
                ("UID FETCH 2".into(), String::new()),
            ],
        )
        .await;
        session.compatibility = crate::providers::for_imap_host("imap.gmail.com");
        assert!(
            session.fetch_headers(&[1]).await.unwrap()[0].provider_identity
                == Some(ProviderIdentity::Gmail(u64::MAX))
        );
        assert!(matches!(
            session.fetch_headers(&[2]).await,
            Err(ImapError::Net(_))
        ));
        assert!(!session.identity_disabled);
        server.await.unwrap();
    }
}
