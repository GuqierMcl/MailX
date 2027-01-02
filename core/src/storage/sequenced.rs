//! Storing messages in folders that have no `folder_sync_cursors` row.
//!
//! IMAP stores through [`super::messages::Storage::store_message_batch`],
//! which refuses to write unless the folder has a cursor for the current
//! `uid_validity`. POP3 has no UIDVALIDITY and no cursor: it owns a folder
//! through `folder_seq` ([`crate::mail::PROXY_GENERATION`]) and mints local
//! UIDs from it. This entry point is that path, and it is deliberately
//! separate so the IMAP guard stays exactly as strict as it was.
//!
//! The caller writes raw MIME to the blob store *before* calling this, the same
//! order the local import and body paths use: a crash then leaves an
//! unreferenced blob for startup GC, never a message row without its bytes.
//!
//! Nothing calls this yet outside its tests: the POP3 round that does (T8)
//! arrives with `RETR` in the next slice.
#![allow(dead_code)]

use rusqlite::{OptionalExtension, params};

use super::{Storage, encode, folder_seq, search_index};
use crate::{
    AppError, ErrorCode,
    mail::{
        BodyFailureCode, BodyRetention, SyncLinkState,
        render::{Rendered, SANITIZER_VERSION, preview},
    },
    sync::headers::MessageRecord,
};

/// How every message in the batch is owned. `linked + authoritative` is POP3:
/// the local copy is the only copy, and the server identity is still known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BatchDefaults {
    pub sync_link_state: SyncLinkState,
    pub body_retention: BodyRetention,
}

/// Raw bytes already in the blob store, plus what rendering them produced.
pub(crate) struct SequencedBody {
    pub blob: super::bodies::StoredBlob,
    pub rendered: Rendered,
}

/// One message for [`Storage::store_sequenced_message_batch`].
pub(crate) struct SequencedMessage {
    /// A fresh id, or the id of an existing row in the same folder, which is
    /// then updated in place and keeps its UID.
    pub message_id: String,
    pub header: MessageRecord,
    /// Absent when the body could not be stored; the row is then header-only.
    pub body: Option<SequencedBody>,
    /// A permanent body failure such as `tooLarge`, recorded so nothing retries.
    pub body_failure: Option<BodyFailureCode>,
}

fn state_text(state: SyncLinkState) -> &'static str {
    match state {
        SyncLinkState::Linked => "linked",
        SyncLinkState::Detached => "detached",
        SyncLinkState::LocalOnly => "local_only",
    }
}

fn retention_text(retention: BodyRetention) -> &'static str {
    match retention {
        BodyRetention::Cache => "cache",
        BodyRetention::Pinned => "pinned",
        BodyRetention::Authoritative => "authoritative",
    }
}

impl Storage {
    /// Stores a batch in one folder that has no sync cursor, allocating local
    /// UIDs from `folder_seq`. Returns the stored UIDs so the caller can thread
    /// conversations and announce new mail.
    ///
    /// The whole batch shares one transaction: a message that cannot be stored
    /// leaves the folder exactly as it was.
    pub(crate) fn store_sequenced_message_batch(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        folder_id: &str,
        defaults: BatchDefaults,
        messages: &[SequencedMessage],
    ) -> Result<Vec<u32>, AppError> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let tx = self.db.transaction()?;
        let uids = Self::store_sequenced_batch_in(
            &tx,
            account_id,
            mailbox_source_id,
            folder_id,
            defaults,
            messages,
            &timestamp,
        )?;
        tx.commit()?;
        self.thread_stored(folder_id, crate::mail::PROXY_GENERATION.get(), &uids);
        Ok(uids)
    }

    /// The body of [`Self::store_sequenced_message_batch`], inside a caller's
    /// transaction. POP3 stores a message and its ledger row atomically, so
    /// the two paths share this instead of each opening its own transaction.
    pub(crate) fn store_sequenced_batch_in(
        tx: &rusqlite::Connection,
        account_id: &str,
        mailbox_source_id: &str,
        folder_id: &str,
        defaults: BatchDefaults,
        messages: &[SequencedMessage],
        timestamp: &str,
    ) -> Result<Vec<u32>, AppError> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        if !Self::sequenced_folder(tx, account_id, mailbox_source_id, folder_id)? {
            return Ok(Vec::new());
        }
        // A folder whose allocator belongs to another generation cannot be
        // written at all: its UIDs would collide with the ones already issued.
        folder_seq::read_highest(tx, folder_id, crate::mail::PROXY_GENERATION)?;
        let mut uids = Vec::with_capacity(messages.len());
        for message in messages {
            let uid = Self::store_sequenced_message(
                tx,
                account_id,
                mailbox_source_id,
                folder_id,
                defaults,
                message,
                timestamp,
            )?;
            uids.push(uid);
        }
        recount_folder(tx, folder_id, timestamp)?;
        Ok(uids)
    }

    /// Whether the folder is still the one the caller means: same account, same
    /// mailbox source, selectable, and the account has not moved on.
    fn sequenced_folder(
        tx: &rusqlite::Connection,
        account_id: &str,
        mailbox_source_id: &str,
        folder_id: &str,
    ) -> Result<bool, AppError> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM folders f JOIN accounts a ON a.id = f.account_id
             WHERE f.id = ?1 AND f.account_id = ?2 AND f.mailbox_source_id = ?3
               AND a.mailbox_source_id = ?3 AND f.selectable = 1)",
            params![folder_id, account_id, mailbox_source_id],
            |row| row.get(0),
        )?)
    }

    fn store_sequenced_message(
        tx: &rusqlite::Connection,
        account_id: &str,
        mailbox_source_id: &str,
        folder_id: &str,
        defaults: BatchDefaults,
        message: &SequencedMessage,
        timestamp: &str,
    ) -> Result<u32, AppError> {
        let existing: Option<(String, u32, u32)> = tx
            .query_row(
                "SELECT folder_id, uid_validity, uid FROM messages
                 WHERE id = ?1 AND account_id = ?2 AND mailbox_source_id = ?3",
                params![message.message_id, account_id, mailbox_source_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let has_attachment = message
            .body
            .as_ref()
            .map(|body| body.rendered.parts.iter().any(|part| !part.is_inline))
            .unwrap_or(message.header.has_attachment);

        let uid = match existing {
            Some((existing_folder, uid_validity, uid)) => {
                // Moving a stored message between folders is the move path's
                // job, which re-mints the UID and keeps the row id; a batch
                // may only refresh a message where it already lives.
                if existing_folder != folder_id
                    || uid_validity != crate::mail::PROXY_GENERATION.get()
                {
                    return Err(AppError::new(ErrorCode::StorageIncompatible));
                }
                Self::update_sequenced_header(tx, message, has_attachment, defaults, timestamp)?;
                uid
            }
            None => {
                let uid = folder_seq::allocate_next(tx, folder_id, crate::mail::PROXY_GENERATION)?;
                let body_state = if message.body.is_some() {
                    "ready"
                } else if message.body_failure.is_some() {
                    // A permanent failure such as `tooLarge`: the header is
                    // stored, the body is known never to arrive.
                    "failed"
                } else {
                    "missing"
                };
                let preview_state = if message.body.is_some() {
                    "ready"
                } else {
                    "missing"
                };
                let preview_version = i64::from(message.body.is_some());
                let preview_text = message
                    .body
                    .as_ref()
                    .map(|body| preview(body.rendered.plain_text.as_deref()))
                    .unwrap_or_default();
                let list_unsubscribe = message.header.list_unsubscribe.clone().or_else(|| {
                    message
                        .body
                        .as_ref()
                        .and_then(|body| body.rendered.list_unsubscribe.clone())
                });
                let list_unsubscribe_post = message
                    .body
                    .as_ref()
                    .map(|body| body.rendered.list_unsubscribe_post)
                    .or(message.header.list_unsubscribe_post);
                tx.execute(
                    "INSERT INTO messages (
                        id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                        message_id_header, subject, from_name, from_address, to_addresses,
                        cc_addresses, reply_to_addresses, received_at, sent_at, size, is_read,
                        is_flagged, is_replied, is_forwarded, flags, has_attachment, remote_state, updated_at,
                        original_message_id, sent_identity_policy, in_reply_to,
                        references_header, body_state, body_failure, preview_state, preview_version, preview,
                        sync_link_state, body_retention, detected_category, is_code_candidate,
                        list_unsubscribe)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                        ?16, ?17, ?18, ?35, ?36, ?19, ?20, 'present', ?21, ?22, ?23, ?24, ?25,
                        ?26, ?27, ?28, ?37, ?29, ?30, ?31, ?32, ?33, ?34)",
                    params![
                        message.message_id,
                        account_id,
                        mailbox_source_id,
                        folder_id,
                        crate::mail::PROXY_GENERATION.get(),
                        uid,
                        message.header.message_id_header,
                        message.header.subject,
                        message.header.from_name,
                        message.header.from_address,
                        encode(&message.header.to_addresses)?,
                        encode(&message.header.cc_addresses)?,
                        encode(&message.header.reply_to_addresses)?,
                        message.header.received_at,
                        message.header.sent_at,
                        message.header.size,
                        message.header.is_read,
                        message.header.is_flagged,
                        encode_flags(&message.header.flags)?,
                        has_attachment,
                        timestamp,
                        message.header.original_message_id,
                        message.header.sent_identity_policy,
                        message.header.in_reply_to,
                        message.header.references_header,
                        body_state,
                        message.body_failure.map(BodyFailureCode::as_db_str),
                        preview_state,
                        preview_text,
                        state_text(defaults.sync_link_state),
                        retention_text(defaults.body_retention),
                        message.header.detected_category.as_db_str(),
                        message.header.is_code_candidate,
                        list_unsubscribe,
                        super::messages::flags_have_answered(&message.header.flags),
                        super::messages::flags_have_forwarded(&message.header.flags),
                        preview_version,
                    ],
                )?;
                super::messages::upsert_unsubscribe_post(
                    tx,
                    &message.message_id,
                    list_unsubscribe_post,
                )?;
                uid
            }
        };
        if let Some(body) = &message.body {
            Self::store_sequenced_body(tx, &message.message_id, body, timestamp)?;
        }
        super::conversations::sync_message_thread_refs_in_tx(
            tx,
            account_id,
            &message.message_id,
            message.header.message_id_header.as_deref(),
            message.header.in_reply_to.as_deref(),
            message.header.references_header.as_deref(),
        )?;
        search_index::refresh_message(tx, &message.message_id)?;
        Ok(uid)
    }

    fn update_sequenced_header(
        tx: &rusqlite::Connection,
        message: &SequencedMessage,
        has_attachment: bool,
        defaults: BatchDefaults,
        timestamp: &str,
    ) -> Result<(), AppError> {
        let body_state = if message.body.is_some() {
            "ready"
        } else if message.body_failure.is_some() {
            "failed"
        } else {
            "missing"
        };
        tx.execute(
            "UPDATE messages SET
                message_id_header = ?2, subject = ?3, from_name = ?4, from_address = ?5,
                to_addresses = ?6, cc_addresses = ?7, reply_to_addresses = ?8,
                received_at = ?9, sent_at = ?10, size = ?11, is_read = ?12, is_flagged = ?13,
                is_replied = CASE WHEN is_replied = 1 THEN 1 ELSE ?28 END,
                is_forwarded = CASE WHEN is_forwarded = 1 THEN 1 ELSE ?29 END,
                flags = ?14,
                -- Once the body is stored, has_attachment comes from its parts.
                has_attachment = CASE WHEN body_state = 'ready' THEN ?15 ELSE has_attachment END,
                remote_state = 'present', updated_at = ?16,
                original_message_id = ?17, sent_identity_policy = ?18, in_reply_to = ?19,
                references_header = ?20,
                -- A permanent failure replaces `missing` but never downgrades a
                -- stored body.
                body_state = CASE WHEN body_state = 'ready' THEN 'ready' ELSE ?21 END,
                body_failure = ?22,
                -- A row whose body is already stored keeps it; a fresh body
                -- replaces the state together with the bytes below.
                preview_state = CASE WHEN ?21 = 'ready' THEN 'ready' ELSE preview_state END,
                preview_version = CASE WHEN ?21 = 'ready' THEN 1 ELSE preview_version END,
                sync_link_state = ?23,
                -- `authoritative` is a fact about where the only copy lives and
                -- is never downgraded by a later store.
                body_retention = CASE WHEN body_retention = 'authoritative' THEN 'authoritative'
                                      ELSE ?24 END,
                detected_category = ?25,
                is_code_candidate = ?26,
                list_unsubscribe = COALESCE(?27, NULLIF(list_unsubscribe, ''))
             WHERE id = ?1",
            params![
                message.message_id,
                message.header.message_id_header,
                message.header.subject,
                message.header.from_name,
                message.header.from_address,
                encode(&message.header.to_addresses)?,
                encode(&message.header.cc_addresses)?,
                encode(&message.header.reply_to_addresses)?,
                message.header.received_at,
                message.header.sent_at,
                message.header.size,
                message.header.is_read,
                message.header.is_flagged,
                encode_flags(&message.header.flags)?,
                has_attachment,
                timestamp,
                message.header.original_message_id,
                message.header.sent_identity_policy,
                message.header.in_reply_to,
                message.header.references_header,
                body_state,
                message.body_failure.map(BodyFailureCode::as_db_str),
                state_text(defaults.sync_link_state),
                retention_text(defaults.body_retention),
                message.header.detected_category.as_db_str(),
                message.header.is_code_candidate,
                message.header.list_unsubscribe,
                super::messages::flags_have_answered(&message.header.flags),
                super::messages::flags_have_forwarded(&message.header.flags),
            ],
        )?;
        super::messages::upsert_unsubscribe_post(
            tx,
            &message.message_id,
            message.header.list_unsubscribe_post,
        )?;
        Ok(())
    }

    fn store_sequenced_body(
        tx: &rusqlite::Connection,
        message_id: &str,
        body: &SequencedBody,
        timestamp: &str,
    ) -> Result<(), AppError> {
        if !valid_hash(&body.blob.sha256) {
            return Err(AppError::new(ErrorCode::Internal));
        }
        let preview_text = preview(body.rendered.plain_text.as_deref());
        let size = i64::try_from(body.blob.size).map_err(|_| AppError::new(ErrorCode::Internal))?;
        tx.execute(
            "INSERT INTO message_bodies
                (message_id, raw_sha256, raw_size, plain_text, sanitized_html,
                 sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(message_id) DO UPDATE SET
                raw_sha256 = excluded.raw_sha256, raw_size = excluded.raw_size,
                plain_text = excluded.plain_text, sanitized_html = excluded.sanitized_html,
                sanitizer_version = excluded.sanitizer_version, links = excluded.links,
                remote_images_blocked = excluded.remote_images_blocked,
                truncated = excluded.truncated",
            params![
                message_id,
                body.blob.sha256,
                size,
                body.rendered.plain_text,
                body.rendered.sanitized_html,
                SANITIZER_VERSION,
                encode(&body.rendered.links)?,
                body.rendered.remote_images_blocked,
                body.rendered.truncated,
                timestamp,
            ],
        )?;
        tx.execute(
            "DELETE FROM message_parts WHERE message_id = ?1",
            [message_id],
        )?;
        {
            let mut parts = tx.prepare(
                "INSERT INTO message_parts (message_id, part_index, content_id, filename,
                    mime_type, size, is_inline)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for part in &body.rendered.parts {
                parts.execute(params![
                    message_id,
                    i64::try_from(part.part_index)
                        .map_err(|_| AppError::new(ErrorCode::Internal))?,
                    part.content_id,
                    part.filename,
                    part.mime_type,
                    i64::try_from(part.size).map_err(|_| AppError::new(ErrorCode::Internal))?,
                    part.is_inline,
                ])?;
            }
        }
        tx.execute(
            "UPDATE messages SET
                preview = ?2,
                list_unsubscribe = COALESCE(?3, NULLIF(list_unsubscribe, ''), '')
             WHERE id = ?1",
            params![message_id, preview_text, body.rendered.list_unsubscribe],
        )?;
        super::messages::upsert_unsubscribe_post(
            tx,
            message_id,
            Some(body.rendered.list_unsubscribe_post),
        )?;
        Ok(())
    }
}

/// A folder's counts come from the rows it holds; POP3 has no STATUS and a
/// local folder has no server at all. Hidden deletions are not counted, as a
/// server would not report them either.
pub(super) fn recount_folder(
    tx: &rusqlite::Connection,
    folder_id: &str,
    timestamp: &str,
) -> Result<(), AppError> {
    tx.execute(
        "UPDATE folders SET
            total_count = (SELECT COUNT(*) FROM messages m
                WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)),
            unread_count = (SELECT COUNT(*) FROM messages m
                WHERE m.folder_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.is_read = 0
                  AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)),
            synced_at = ?2
         WHERE id = ?1",
        params![folder_id, timestamp],
    )?;
    Ok(())
}

fn encode_flags(flags: &[String]) -> Result<String, AppError> {
    let mut sorted = flags.to_vec();
    sorted.sort_by_key(|flag| flag.to_ascii_lowercase());
    sorted.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    encode(&sorted)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;

    use super::*;
    use crate::mail::{BodyState, MailAddress, render};
    use crate::storage::bodies::StoredBlob;
    use crate::storage::messages::ValidatedEmailQuery;

    const ACCOUNT: &str = "11111111-1111-4111-8111-111111111111";
    const SOURCE: &str = "source";

    struct Fixture {
        _directory: TempDir,
        storage: Storage,
        inbox: String,
    }

    fn fixture() -> Fixture {
        let directory = TempDir::new().unwrap();
        let storage = Storage::open(directory.path()).unwrap();
        storage
            .db
            .execute(
                "INSERT INTO accounts(id, revision, display_name, color, sender_name,
                    use_provider_icon, sync_window, email_address, provider_id,
                    mailbox_source_id, created_at, updated_at, mail_backend, protocol_kind)
                 VALUES (?1, 1, 'POP3', NULL, NULL, 0, 'days30', 'alice@example.com', NULL,
                    ?2, 't', 't', 'imapSmtp', 'pop3')",
                params![ACCOUNT, SOURCE],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO auth_profiles(account_id, id, kind, config_version, generation,
                    secret_ref, trusted_endpoints_json)
                 VALUES (?1, 'profile', 'password', 1, 1, 'secret', '[]')",
                [ACCOUNT],
            )
            .unwrap();
        storage
            .db
            .execute(
                "INSERT INTO pop3_connections(account_id, host, port, tls, username,
                    auth_profile_id)
                 VALUES (?1, 'pop3.example.com', 995, 'implicit', 'alice', 'profile')",
                [ACCOUNT],
            )
            .unwrap();
        Storage::ensure_pop3_folders(&storage.db, ACCOUNT, SOURCE).unwrap();
        let inbox: String = storage
            .db
            .query_row(
                "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox'",
                [ACCOUNT],
                |row| row.get(0),
            )
            .unwrap();
        Fixture {
            _directory: directory,
            storage,
            inbox,
        }
    }

    fn record(subject: &str) -> MessageRecord {
        MessageRecord {
            uid: 0,
            message_id_header: Some(format!("<{subject}@example.com>")),
            original_message_id: None,
            provider_identity: None,
            sent_identity_policy: "",
            in_reply_to: None,
            references_header: None,
            subject: subject.to_owned(),
            from_name: Some("Sender".into()),
            from_address: "sender@example.com".into(),
            to_addresses: vec![MailAddress {
                name: None,
                address: "alice@example.com".into(),
            }],
            cc_addresses: vec![],
            reply_to_addresses: vec![],
            received_at: "2026-12-01T10:00:00.000Z".into(),
            sent_at: None,
            size: None,
            is_read: false,
            is_flagged: false,
            flags: vec![],
            has_attachment: false,
            detected_category: crate::mail::MailCategory::personal(),
            is_code_candidate: false,
            list_unsubscribe: None,
            list_unsubscribe_post: None,
        }
    }

    fn raw_message(subject: &str, body: &str) -> Vec<u8> {
        format!(
            "From: Sender <sender@example.com>\r\n\
             To: alice@example.com\r\n\
             Subject: {subject}\r\n\
             Message-ID: <{subject}@example.com>\r\n\
             Date: Tue, 01 Dec 2026 10:00:00 +0000\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             {body}\r\n"
        )
        .into_bytes()
    }

    fn message(storage: &Storage, id: &str, subject: &str) -> SequencedMessage {
        let raw = raw_message(subject, &format!("body of {subject}"));
        let blob = storage.blobs.put(&raw).unwrap();
        let rendered = render::render(&raw, id).unwrap();
        SequencedMessage {
            message_id: id.to_owned(),
            header: record(subject),
            body: Some(SequencedBody { blob, rendered }),
            body_failure: None,
        }
    }

    const DEFAULTS: BatchDefaults = BatchDefaults {
        sync_link_state: SyncLinkState::Linked,
        body_retention: BodyRetention::Authoritative,
    };

    fn store(fixture: &mut Fixture, messages: &[SequencedMessage]) -> Vec<u32> {
        let inbox = fixture.inbox.clone();
        fixture
            .storage
            .store_sequenced_message_batch(ACCOUNT, SOURCE, &inbox, DEFAULTS, messages)
            .unwrap()
    }

    fn message_row(
        storage: &Storage,
        id: &str,
    ) -> (u32, u32, String, String, String, Option<String>) {
        storage
            .db
            .query_row(
                "SELECT uid, uid_validity, body_state, sync_link_state, body_retention, body_failure
                 FROM messages WHERE id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap()
    }

    /// Counts rows for the fixture account; the account id is inlined so the
    /// caller can use `?1` in the SQL and bind nothing.
    fn count(storage: &Storage, sql: &str) -> u32 {
        storage
            .db
            .query_row(sql, params![ACCOUNT], |row| row.get(0))
            .unwrap()
    }

    /// A count over an account-free predicate.
    fn count_plain(storage: &Storage, sql: &str) -> u32 {
        storage.db.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn a_batch_lands_in_a_folder_without_a_sync_cursor() {
        let mut fixture = fixture();
        let batch = [
            message(&fixture.storage, "m1", "First"),
            message(&fixture.storage, "m2", "Second"),
        ];
        let stored = store(&mut fixture, &batch);
        assert_eq!(stored, vec![1, 2]);
        let (uid, generation, body_state, link, retention, failure) =
            message_row(&fixture.storage, "m1");
        assert_eq!(uid, 1);
        assert_eq!(generation, crate::mail::PROXY_GENERATION.get());
        assert_eq!(body_state, "ready");
        assert_eq!(link, "linked");
        assert_eq!(retention, "authoritative");
        assert_eq!(failure, None);
        // The whole point: no cursor row exists for a POP3 folder.
        assert_eq!(
            count(
                &fixture.storage,
                "SELECT COUNT(*) FROM folder_sync_cursors WHERE folder_id IN
                   (SELECT id FROM folders WHERE account_id = ?1)"
            ),
            0
        );
        // Counts come from the rows the folder now holds.
        let (total, unread): (u32, u32) = fixture
            .storage
            .db
            .query_row(
                "SELECT total_count, unread_count FROM folders WHERE id = ?1",
                [&fixture.inbox],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((total, unread), (2, 2));

        // The normal read path sees them in the list and in search.
        let listed = fixture
            .storage
            .list_emails(&ValidatedEmailQuery {
                query: crate::mail::EmailListQuery {
                    folder_id: Some(fixture.inbox.clone()),
                    ..Default::default()
                },
                cursor: None,
                limit: 50,
            })
            .unwrap();
        assert_eq!(listed.items.len(), 2);
        assert!(
            listed
                .items
                .iter()
                .all(|item| item.body_state == BodyState::Ready)
        );
        let found = fixture
            .storage
            .list_emails(&ValidatedEmailQuery {
                query: crate::mail::EmailListQuery {
                    folder_id: Some(fixture.inbox.clone()),
                    text: Some("body of Second".into()),
                    ..Default::default()
                },
                cursor: None,
                limit: 50,
            })
            .unwrap();
        assert_eq!(found.items.len(), 1, "the body text is in the search index");
        assert_eq!(found.items[0].id, "m2");
    }

    #[test]
    fn storing_the_same_message_again_updates_it_and_keeps_its_uid() {
        let mut fixture = fixture();
        let first = message(&fixture.storage, "m1", "First");
        assert_eq!(store(&mut fixture, &[first]), vec![1]);

        let mut again = message(&fixture.storage, "m1", "First");
        again.header.subject = "Renamed".into();
        again.header.is_read = true;
        assert_eq!(store(&mut fixture, &[again]), vec![1], "the UID is stable");

        let (subject, is_read, count): (String, bool, u32) = fixture
            .storage
            .db
            .query_row(
                "SELECT subject, is_read, (SELECT COUNT(*) FROM messages WHERE account_id = ?1)
                 FROM messages WHERE id = 'm1'",
                [ACCOUNT],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(subject, "Renamed");
        assert!(is_read);
        assert_eq!(count, 1);
    }

    #[test]
    fn a_new_message_never_reuses_a_uid_after_a_deletion() {
        let mut fixture = fixture();
        let first = message(&fixture.storage, "m1", "First");
        store(&mut fixture, &[first]);
        fixture
            .storage
            .db
            .execute("DELETE FROM messages WHERE id = 'm1'", [])
            .unwrap();
        // The allocator's watermark lives in `folder_seq`, not in the rows.
        let second = message(&fixture.storage, "m2", "Second");
        assert_eq!(store(&mut fixture, &[second]), vec![2]);
    }

    #[test]
    fn a_permanent_body_failure_stores_the_header_only() {
        let mut fixture = fixture();
        let mut oversized = message(&fixture.storage, "m1", "Huge");
        oversized.body = None;
        oversized.body_failure = Some(BodyFailureCode::TooLarge);
        store(&mut fixture, &[oversized]);
        let (.., body_state, link, retention, failure) = message_row(&fixture.storage, "m1");
        assert_eq!(body_state, "failed");
        assert_eq!(failure.as_deref(), Some("tooLarge"));
        // The header row is still a POP3 message whose only copy is local.
        assert_eq!(link, "linked");
        assert_eq!(retention, "authoritative");
        let bodies = count_plain(
            &fixture.storage,
            "SELECT COUNT(*) FROM message_bodies WHERE message_id = 'm1'",
        );
        assert_eq!(bodies, 0);
        // A search still finds it by its header.
        let found = fixture
            .storage
            .list_emails(&ValidatedEmailQuery {
                query: crate::mail::EmailListQuery {
                    folder_id: Some(fixture.inbox.clone()),
                    text: Some("Huge".into()),
                    ..Default::default()
                },
                cursor: None,
                limit: 50,
            })
            .unwrap();
        assert_eq!(found.items.len(), 1);
        assert_eq!(found.items[0].body_state, BodyState::Failed);
    }

    #[test]
    fn a_failed_batch_leaves_the_folder_untouched() {
        let mut fixture = fixture();
        // A row that already belongs to another folder cannot be refreshed into
        // the inbox; the batch must fail before writing its first message.
        let other = fixture
            .storage
            .db
            .query_row(
                "SELECT id FROM folders WHERE account_id = ?1 AND role = 'trash'",
                [ACCOUNT],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        fixture
            .storage
            .db
            .execute(
                "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity,
                    uid, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
                    received_at, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
                 VALUES ('elsewhere', ?1, ?2, ?3, 1, 1, 'Elsewhere', 'sender@example.com',
                    '[]', '[]', '[]', 't', 1, 0, '[]', 0, 'present', 't')",
                params![ACCOUNT, SOURCE, other],
            )
            .unwrap();
        let mut elsewhere = message(&fixture.storage, "elsewhere", "Elsewhere");
        elsewhere.header.subject = "Moved in".into();

        let inbox = fixture.inbox.clone();
        let error = fixture
            .storage
            .store_sequenced_message_batch(
                ACCOUNT,
                SOURCE,
                &inbox,
                DEFAULTS,
                &[message(&fixture.storage, "fresh", "Fresh"), elsewhere],
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::StorageIncompatible);
        assert_eq!(
            count(
                &fixture.storage,
                "SELECT COUNT(*) FROM messages WHERE account_id = ?1"
            ),
            1,
            "only the seeded row remains"
        );
        assert_eq!(
            count_plain(
                &fixture.storage,
                "SELECT COUNT(*) FROM message_bodies WHERE message_id = 'fresh'"
            ),
            0
        );
    }

    #[test]
    fn a_message_in_another_account_is_refused() {
        let mut fixture = fixture();
        fixture
            .storage
            .db
            .execute(
                "INSERT INTO accounts(id, revision, display_name, email_address,
                    mailbox_source_id, created_at, updated_at, mail_backend, protocol_kind)
                 VALUES ('22222222-2222-4222-8222-222222222222', 1, 'Other',
                    'other@example.com', 'other', 't', 't', 'imapSmtp', 'pop3')",
                [],
            )
            .unwrap();
        fixture
            .storage
            .db
            .execute(
                "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name, role,
                    selectable, attributes, unread_count, total_count, synced_at)
                 VALUES ('other-inbox', '22222222-2222-4222-8222-222222222222', 'other',
                    'INBOX', 'INBOX', 'inbox', 1, '[]', 0, 0, '')",
                [],
            )
            .unwrap();
        let inbox = fixture.inbox.clone();
        let message = message(&fixture.storage, "m1", "First");
        assert!(
            fixture
                .storage
                .store_sequenced_message_batch(ACCOUNT, SOURCE, "other-inbox", DEFAULTS, &[message])
                .unwrap()
                .is_empty(),
            "a folder of another account is not silently written"
        );
        let _ = inbox;
        assert_eq!(
            count(
                &fixture.storage,
                "SELECT COUNT(*) FROM messages WHERE account_id = ?1"
            ),
            0
        );
    }

    #[test]
    fn a_detached_or_local_folder_allocator_is_refused() {
        let mut fixture = fixture();
        // A folder whose allocator belongs to a different generation must not
        // receive UIDs that its readers would interpret as another origin.
        fixture
            .storage
            .db
            .execute(
                "UPDATE folder_seq SET generation = 7 WHERE folder_id = ?1",
                [&fixture.inbox],
            )
            .unwrap();
        let inbox = fixture.inbox.clone();
        let error = fixture
            .storage
            .store_sequenced_message_batch(
                ACCOUNT,
                SOURCE,
                &inbox,
                DEFAULTS,
                &[message(&fixture.storage, "m1", "First")],
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::StorageIncompatible);
    }

    #[test]
    fn an_empty_batch_writes_nothing() {
        let mut fixture = fixture();
        assert!(store(&mut fixture, &[]).is_empty());
        assert_eq!(
            count(
                &fixture.storage,
                "SELECT COUNT(*) FROM messages WHERE account_id = ?1"
            ),
            0
        );
    }

    #[test]
    fn the_stored_blob_can_be_read_back() {
        let fixture = fixture();
        let raw = raw_message("m1", "readable body");
        let blob: StoredBlob = fixture.storage.blobs.put(&raw).unwrap();
        assert_eq!(blob.size as usize, raw.len());
        assert_eq!(
            blob.sha256,
            format!("{:x}", Sha256::digest(&raw)),
            "the stored hash is the content address of the raw bytes"
        );
        assert!(fixture.storage.blobs.read(&blob).is_ok());
    }
}
