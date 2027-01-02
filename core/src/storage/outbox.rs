//! Send queue rows (docs/architecture/sending.md sections 5, 6 and 10).
//!
//! Every state change is a single guarded `UPDATE ... WHERE state = ...`, so
//! the worker starting an attempt and the user canceling cannot both win:
//! whichever statement runs second matches no row.
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};

use super::{
    Storage,
    bodies::{BlobStore, StoredBlob},
    decode, encode,
};
use crate::{
    AppError, ErrorCode,
    identities::{SenderIdentity, sender_identity},
    send::clock::stamp,
    send::types::{
        DraftChange, DraftChanged, OutboxError, OutboxItem, OutboxResolution, OutboxState,
        ServerReplyInfo,
    },
    smtp::message::SmtpEnvelope,
};

/// Everything but the MIME bytes.
const COLUMNS: &str = "id, draft_id, account_id, message_id, subject, recipients_preview,
    COALESCE(json_extract(envelope, '$.explicitRecipientCount'), recipient_count), state, not_before, data_started_at, attempts, next_attempt_at,
    first_queued_at, last_error, accepted_at, server_reply, server_copy_message_id,
    resolution, superseded_by, created_at, updated_at, json_extract(envelope, '$.from'),
    json_quote(copy_status), copy_error, scheduled_at";

/// A draft is held by the queue while one of its items is in flight, waiting,
/// or an `unknown` the user has not settled.
const LIVE: &str = "(state IN ('queued', 'sending') OR (state = 'unknown' AND resolution IS NULL))";

/// Filters json_each(envelope, '$.recipients') j to the draft's recipients.
/// Before automatic Bcc every envelope recipient was explicit.
pub(super) const EXPLICIT_RECIPIENT: &str = "j.key < COALESCE(json_extract(envelope, '$.explicitRecipientCount'), json_array_length(envelope, '$.recipients'))";

pub(crate) struct NewOutbox<'a> {
    pub id: &'a str,
    pub draft_id: Option<&'a str>,
    pub account_id: &'a str,
    pub client_mutation_id: &'a str,
    pub canonical: &'a str,
    pub message_id: &'a str,
    pub snapshot: &'a StoredBlob,
    /// What the snapshot was built from; the insert fails if the draft moved on.
    pub frozen: Option<&'a FrozenDraft>,
    pub envelope: &'a SmtpEnvelope,
    pub subject: &'a str,
    pub recipients_preview: &'a [String],
    /// Plain-text excerpt for the local Sent copy row (sending.md section 9.2).
    pub preview: &'a str,
    /// Regular (non-inline) attachments frozen into the snapshot.
    pub attachment_count: u32,
    pub not_before: DateTime<Utc>,
    pub scheduled_at: Option<DateTime<Utc>>,
    pub watch_reply_until: Option<DateTime<Utc>>,
    pub now: DateTime<Utc>,
}

/// The draft state a snapshot was built from (sending.md section 16.6).
pub(crate) struct FrozenDraft {
    pub revision: u32,
    /// Every regular attachment and the inline images the body references.
    pub attachment_ids: Vec<String>,
}

struct SentCopyTarget {
    source: String,
    folder: Option<String>,
    status: crate::SentCopyStatus,
    error: Option<&'static str>,
}

/// What the worker needs to attempt one item.
pub(crate) struct ClaimedJob {
    pub item: OutboxItem,
    pub retry_started_at: DateTime<Utc>,
    /// The frozen MIME bytes; `None` when the row has no snapshot (released or lost).
    pub snapshot: Option<StoredBlob>,
    pub blobs: BlobStore,
    pub envelope: SmtpEnvelope,
}

pub(crate) enum Claim {
    Job(Box<ClaimedJob>),
    /// Nothing is due; the earliest time something becomes due, if anything is queued.
    Wait(Option<DateTime<Utc>>),
}

/// The effect of a state change the host should hear about.
#[derive(Debug)]
pub(crate) struct Changed {
    pub item: OutboxItem,
    pub draft: Option<DraftChanged>,
    /// Source messages newly marked replied / forwarded when an outbox send was accepted.
    pub marked_source_emails: Vec<String>,
    /// Whether `flag_changes` received a new pending response-flag write-back.
    pub queued_flag_writeback: bool,
}

impl Changed {
    pub(crate) fn plain(item: OutboxItem, draft: Option<DraftChanged>) -> Self {
        Self {
            item,
            draft,
            marked_source_emails: Vec::new(),
            queued_flag_writeback: false,
        }
    }
}

fn parse(row: &Row<'_>) -> rusqlite::Result<Result<OutboxItem, AppError>> {
    let preview: String = row.get(5)?;
    let state: String = row.get(7)?;
    let last_error: Option<String> = row.get(13)?;
    let reply: Option<String> = row.get(15)?;
    let resolution: Option<String> = row.get(17)?;
    let sender_email_address: String = row.get(21)?;
    let copy_status: String = row.get(22)?;
    let copy_error = row.get(23)?;
    let scheduled_at: Option<String> = row.get(24)?;
    let base = (
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(6)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(14)?,
        row.get(16)?,
        row.get(18)?,
        row.get(19)?,
        row.get(20)?,
    );
    #[allow(clippy::type_complexity)]
    let base: (
        String,
        Option<String>,
        String,
        String,
        String,
        u32,
        String,
        Option<String>,
        u32,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        String,
    ) = base;
    Ok((|| {
        Ok(OutboxItem {
            id: base.0,
            draft_id: base.1,
            account_id: base.2,
            sender_email_address,
            message_id: base.3,
            subject: base.4,
            recipients: decode(&preview)?,
            recipient_count: base.5,
            state: OutboxState::parse(&state)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?,
            not_before: base.6,
            scheduled_at,
            data_started_at: base.7,
            attempts: base.8,
            next_attempt_at: base.9,
            first_queued_at: base.10,
            error: last_error.map(|text| decode(&text)).transpose()?,
            accepted_at: base.11,
            server_reply: reply.map(|text| decode(&text)).transpose()?,
            server_copy_message_id: base.12,
            copy_status: decode(&copy_status)?,
            copy_error,
            resolution: resolution
                .map(|text| {
                    OutboxResolution::parse(&text)
                        .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
                })
                .transpose()?,
            superseded_by: base.13,
            created_at: base.14,
            updated_at: base.15,
        })
    })())
}

fn item_in(db: &rusqlite::Connection, id: &str) -> Result<OutboxItem, AppError> {
    db.query_row(
        &format!("SELECT {COLUMNS} FROM outbox WHERE id = ?1"),
        [id],
        parse,
    )
    .optional()?
    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?
}

pub(super) fn live_for_draft(db: &rusqlite::Connection, draft_id: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM outbox WHERE draft_id = ?1 AND {LIVE})"),
        [draft_id],
        |row| row.get(0),
    )?)
}

/// `Some` when the draft still exists and the queue just let go of it.
fn unlocked(item: &OutboxItem) -> Option<DraftChanged> {
    item.draft_id.as_ref().map(|draft_id| DraftChanged {
        draft_id: draft_id.clone(),
        account_id: item.account_id.clone(),
        change: DraftChange::Unlocked,
    })
}

/// Lets go of the snapshots of a draft's failed and canceled items: nothing
/// resends them, and the next cleanup may free the blobs.
fn release_snapshots(tx: &rusqlite::Connection, draft_id: &str, now: &str) -> Result<(), AppError> {
    let hashes: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT snapshot_hash FROM outbox
             WHERE draft_id = ?1 AND state IN ('failed', 'canceled') AND snapshot_hash IS NOT NULL",
        )?;
        stmt.query_map([draft_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    super::bodies::retire_blob_hashes(
        tx,
        hashes.iter().map(String::as_str),
        "release_outbox_snapshots",
        now,
    )?;
    tx.execute(
        "UPDATE outbox SET snapshot_hash = NULL, snapshot_size = NULL, snapshot_released_at = ?2
         WHERE draft_id = ?1 AND state IN ('failed', 'canceled') AND snapshot_hash IS NOT NULL",
        params![draft_id, now],
    )?;
    Ok(())
}

/// Deletes a draft together with its failed and canceled items. Nothing can
/// resend those once the draft is gone, and with `draft_id` cleared they would
/// stay in the outbox with no way to edit them. Their snapshots become
/// unreferenced, so the next cleanup frees the blobs. Returns whether the draft
/// existed.
pub(super) fn delete_draft_and_dead_sends(
    tx: &rusqlite::Connection,
    draft_id: &str,
) -> Result<bool, AppError> {
    let retired_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let hashes: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT snapshot_hash FROM outbox
             WHERE draft_id = ?1 AND state IN ('failed', 'canceled') AND snapshot_hash IS NOT NULL
             UNION
             SELECT blob_hash FROM draft_attachments WHERE draft_id = ?1",
        )?;
        stmt.query_map([draft_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?
    };
    tx.execute(
        "DELETE FROM outbox WHERE draft_id = ?1 AND state IN ('failed', 'canceled')",
        [draft_id],
    )?;
    let source: Option<String> = tx
        .prepare_cached("SELECT source_email_id FROM drafts WHERE id=?1")?
        .query_row([draft_id], |r| r.get(0))
        .optional()?
        .flatten();
    let deleted = tx.execute("DELETE FROM drafts WHERE id = ?1", [draft_id])? == 1;
    if deleted && let Some(message) = source {
        super::moves::recovery::draft_removed(tx, &message, &retired_at)?;
    }
    if deleted {
        super::bodies::retire_blob_hashes(
            tx,
            hashes.iter().map(String::as_str),
            "delete_draft",
            &retired_at,
        )?;
    }
    Ok(deleted)
}

/// Reconcile accepted sends against current, visible Sent identities. Used in
/// both arrival orders and at startup; provider rules have already extracted
/// the optional original identity. Standard IDs take precedence over aliases.
pub(crate) fn reconcile_sent_copies(
    tx: &rusqlite::Connection,
    account_id: &str,
    folder_id: Option<&str>,
    now: &str,
) -> Result<usize, AppError> {
    let pending: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM outbox INDEXED BY outbox_unreconciled_sent
             WHERE account_id = ?1 AND state = 'accepted'
               AND copy_status IN ('notNeeded','written') AND server_copy_message_id IS NULL
               AND (?2 IS NULL OR copy_folder_id = ?2
                 OR (copy_folder_id IS NULL AND copy_status = 'notNeeded'
                     AND EXISTS(SELECT 1 FROM folders WHERE id = ?2 AND role = 'sent'))))",
        )?
        .query_row(params![account_id, folder_id], |row| row.get(0))?;
    if !pending {
        return Ok(0);
    }
    let host: String = tx
        .prepare_cached(
            "SELECT host FROM mail_connections WHERE account_id = ?1 AND protocol = 'imap'",
        )?
        .query_row([account_id], |row| row.get(0))
        .optional()?
        .unwrap_or_default();
    let policy = crate::providers::for_imap_host(&host).policy_key();
    let server_saves_sent = match Storage::account_backend_in(tx, account_id) {
        Ok(profile) => matches!(
            profile.backend,
            crate::accounts::backend::MailBackend::Ews
                | crate::accounts::backend::MailBackend::Graph
        ),
        Err(error) if error.code == ErrorCode::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let account_source_id: Option<String> = tx
        .prepare_cached("SELECT mailbox_source_id FROM accounts WHERE id = ?1")?
        .query_row([account_id], |row| row.get(0))
        .optional()?;
    let Some(account_source_id) = account_source_id else {
        return Ok(0);
    };

    struct PendingOutbox {
        id: String,
        trimmed_msg_id: String,
        from_lower: Option<String>,
        copy_status: String,
        copy_folder_id: Option<String>,
        copy_source_id: Option<String>,
        copy_remote_name: Option<String>,
        copy_target_uid_validity: Option<i64>,
        copy_uid_validity: Option<i64>,
        copy_uid: Option<i64>,
    }

    let pending_rows: Vec<PendingOutbox> = {
        let mut stmt = tx.prepare_cached(
            "SELECT o.id, trim(o.message_id, '<>'), lower(json_extract(o.envelope, '$.from')),
                    o.copy_status, o.copy_folder_id, o.copy_source_id, o.copy_remote_name,
                    o.copy_target_uid_validity, o.copy_uid_validity, o.copy_uid
             FROM outbox o INDEXED BY outbox_unreconciled_sent
             WHERE o.account_id = ?1 AND o.state = 'accepted'
               AND o.server_copy_message_id IS NULL
               AND o.copy_status IN ('notNeeded','written')",
        )?;
        stmt.query_map([account_id], |row| {
            Ok(PendingOutbox {
                id: row.get(0)?,
                trimmed_msg_id: row.get(1)?,
                from_lower: row.get(2)?,
                copy_status: row.get(3)?,
                copy_folder_id: row.get(4)?,
                copy_source_id: row.get(5)?,
                copy_remote_name: row.get(6)?,
                copy_target_uid_validity: row.get(7)?,
                copy_uid_validity: row.get(8)?,
                copy_uid: row.get(9)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };

    // Probe 1: Exact `(folder_id, uid_validity, uid)` UNIQUE index lookup for IMAP APPENDUID copies.
    let mut probe_uid = tx.prepare_cached(
        "SELECT m.id, COALESCE(m.message_id_header, '')
         FROM messages m
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.folder_id = ?1 AND m.uid_validity = ?2 AND m.uid = ?3
           AND m.account_id = ?4 AND m.mailbox_source_id = ?5
           AND (?6 IS NULL OR m.folder_id = ?6)
           AND f.selectable = 1 AND f.origin = 'remote' AND f.role NOT IN ('junk','trash')
           AND (?7 IS NULL OR ?7 = m.mailbox_source_id)
           AND (?8 IS NULL OR ?8 = f.remote_name)
           AND (?9 IS NULL OR ?9 = m.uid_validity)
           AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
         LIMIT 1",
    )?;
    // Probe 2: Indexed `(account_id, message_id_header)` lookup.
    let mut probe_msg_id = tx.prepare_cached(
        "SELECT m.id, COALESCE(m.message_id_header, '')
         FROM messages m INDEXED BY messages_by_message_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.account_id = ?1 AND m.message_id_header = ?2
           AND m.mailbox_source_id = ?3
           AND (?4 IS NULL OR m.folder_id = ?4)
           AND f.selectable = 1 AND f.origin = 'remote' AND f.role NOT IN ('junk','trash')
           AND (?5 IS NULL OR ?5 = m.mailbox_source_id
                OR (?6 = 'notNeeded' AND ?7 IS NULL AND ?8))
           AND (?9 IS NULL OR ?9 = f.remote_name)
           AND (?10 IS NULL OR ?10 = m.uid_validity)
           AND (f.id = ?7 OR (?7 IS NULL AND ?6 = 'notNeeded' AND f.role = 'sent'))
           AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
         LIMIT 2",
    )?;
    // Probe 3: Indexed partial `(account_id, original_message_id)` lookup for provider-rewritten IDs.
    let mut probe_orig_id = tx.prepare_cached(
        "SELECT m.id, COALESCE(m.message_id_header, '')
         FROM messages m INDEXED BY messages_by_original_message_id
         JOIN folders f ON f.id = m.folder_id AND f.account_id = m.account_id
              AND f.mailbox_source_id = m.mailbox_source_id
         WHERE m.account_id = ?1 AND m.original_message_id = ?2
           AND m.original_message_id IS NOT NULL
           AND m.mailbox_source_id = ?3
           AND m.sent_identity_policy = ?4
           AND lower(m.from_address) = ?5
           AND (?6 IS NULL OR m.folder_id = ?6)
           AND f.selectable = 1 AND f.origin = 'remote' AND f.role NOT IN ('junk','trash')
           AND (?7 IS NULL OR ?7 = m.mailbox_source_id
                OR (?8 = 'notNeeded' AND ?9 IS NULL AND ?10))
           AND (?11 IS NULL OR ?11 = f.remote_name)
           AND (?12 IS NULL OR ?12 = m.uid_validity)
           AND (f.id = ?9 OR (?9 IS NULL AND ?8 = 'notNeeded' AND f.role = 'sent'))
           AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions)
           AND NOT EXISTS (SELECT 1 FROM message_deletions d WHERE d.message_id = m.id)
           AND NOT EXISTS (SELECT 1 FROM outbox direct WHERE direct.account_id = m.account_id
               AND direct.message_id IN (m.message_id_header, '<' || m.message_id_header || '>'))
         LIMIT 2",
    )?;

    let mut matched_entries = Vec::new();
    for row in pending_rows {
        let mut found: Option<(String, String)> = None;
        let mut ambiguous_native = false;
        // Standard Message-ID match first (matches original precedence).
        if !row.trimmed_msg_id.is_empty() {
            let mut native = probe_msg_id.query_map(
                params![
                    account_id,
                    row.trimmed_msg_id,
                    account_source_id,
                    folder_id,
                    row.copy_source_id,
                    row.copy_status,
                    row.copy_folder_id,
                    server_saves_sent,
                    row.copy_remote_name,
                    row.copy_target_uid_validity,
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            found = native.next().transpose()?;
            if native.next().transpose()?.is_some() {
                // Only an exact APPENDUID may disambiguate native deliveries.
                found = None;
                ambiguous_native = true;
            }
        }
        if found.is_none()
            && row.copy_status == "written"
            && let (Some(cfid), Some(cuv), Some(cuid)) =
                (&row.copy_folder_id, row.copy_uid_validity, row.copy_uid)
        {
            found = probe_uid
                .query_row(
                    params![
                        cfid,
                        cuv,
                        cuid,
                        account_id,
                        account_source_id,
                        folder_id,
                        row.copy_source_id,
                        row.copy_remote_name,
                        row.copy_target_uid_validity,
                    ],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
        }
        if found.is_none() && ambiguous_native {
            continue;
        }
        if found.is_none()
            && !row.trimmed_msg_id.is_empty()
            && let Some(ref from_lower) = row.from_lower
        {
            // A provider alias is fallback evidence only. Carrying a watch
            // to both a native delivery and an alias would notify twice.
            let mut aliases = probe_orig_id.query_map(
                params![
                    account_id,
                    row.trimmed_msg_id,
                    account_source_id,
                    policy,
                    from_lower,
                    folder_id,
                    row.copy_source_id,
                    row.copy_status,
                    row.copy_folder_id,
                    server_saves_sent,
                    row.copy_remote_name,
                    row.copy_target_uid_validity,
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            found = aliases.next().transpose()?;
            if aliases.next().transpose()?.is_some() {
                continue;
            }
        }
        if let Some((msg_id, msg_hdr)) = found {
            let native = !ambiguous_native && msg_hdr == row.trimmed_msg_id;
            matched_entries.push((row, msg_id, native));
        }
    }
    drop(probe_uid);
    drop(probe_msg_id);
    drop(probe_orig_id);

    let mut reconciled = 0;
    for (row, matched_msg_id, native) in &matched_entries {
        let old_key = format!("o:{}", row.id);
        let new_key = super::organization::key(tx, matched_msg_id)?;
        if !super::organization::adopt_sent(
            tx,
            account_id,
            &row.id,
            &row.trimmed_msg_id,
            native.then_some(new_key.as_str()),
        )? {
            // The local snapshot is still the only safe home for its bindings.
            continue;
        }
        tx.prepare_cached(
            "INSERT OR IGNORE INTO message_tags (account_id, mailbox_source_id, archive_key, tag_id, created_at)
             SELECT account_id, mailbox_source_id, ?4, tag_id, created_at
             FROM message_tags
             WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                AND NOT EXISTS(SELECT 1 FROM organization_decisions d WHERE d.account_id=?1 AND d.mailbox_source_id=?2
                    AND d.archive_key=?4 AND d.item='tag:'||message_tags.tag_id AND d.removed=1)",
        )?
        .execute(params![account_id, account_source_id, old_key, new_key])?;
        let carried_watch = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO message_reply_watches
                    (account_id, mailbox_source_id, archive_key, watched_at, due_at, overdue_at, notified_at, reminder_dismissed)
                 SELECT account_id, mailbox_source_id, ?4, watched_at, due_at, overdue_at, notified_at, reminder_dismissed
                 FROM message_reply_watches
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3
                   AND NOT EXISTS(SELECT 1 FROM organization_decisions d WHERE d.account_id=?1 AND d.mailbox_source_id=?2
                    AND d.archive_key=?4 AND d.item='watch')",
            )?
            .execute(params![account_id, account_source_id, old_key, new_key])?;
        if carried_watch > 0 {
            tx.prepare_cached(
                "DELETE FROM message_reply_watches
                 WHERE account_id = ?1 AND mailbox_source_id = ?2 AND archive_key = ?3",
            )?
            .execute(params![account_id, account_source_id, old_key])?;
        }
        if let Some(hash) = tx
            .prepare_cached(
                "SELECT snapshot_hash FROM outbox
                 WHERE id = ?1 AND state = 'accepted' AND server_copy_message_id IS NULL",
            )?
            .query_row([&row.id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
        {
            super::bodies::retire_blob_hashes(tx, [hash.as_str()], "reconcile_sent_copy", now)?;
        }
        tx.prepare_cached(
            "UPDATE outbox SET server_copy_message_id = message_id, snapshot_hash = NULL,
             snapshot_size = NULL, snapshot_released_at = ?2, updated_at = ?2,
             copy_status = CASE WHEN copy_status = 'notNeeded' THEN 'notNeeded' ELSE 'written' END,
             copy_error = NULL, copy_next_attempt_at = NULL
             WHERE id = ?1 AND state = 'accepted' AND server_copy_message_id IS NULL",
        )?
        .execute(params![row.id, now])?;
        super::search_index::remove_local(tx, &row.id)?;
        reconciled += 1;
    }
    Ok(reconciled)
}

impl Storage {
    pub(crate) fn alias_smtp_ids(
        &self,
        account_id: &str,
    ) -> Result<std::collections::HashSet<String>, AppError> {
        let mut stmt = self
            .db
            .prepare("SELECT identity_id FROM identity_smtp WHERE account_id=?1")?;
        Ok(stmt
            .query_map([account_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Accounts that have sent, the most recent first; a send that was undone
    /// does not count. Used to pick the sender of a new mail when the user has
    /// not fixed one. Rows go with their account, so every id names an
    /// existing account.
    pub(crate) fn recent_sender_accounts(&self) -> Result<Vec<String>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT account_id FROM outbox WHERE state <> 'canceled'
             GROUP BY account_id ORDER BY MAX(created_at) DESC, MAX(rowid) DESC",
        )?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Moves snapshots that predate migration 14 out of `outbox.mime` into the
    /// blob store. Idempotent: the blob is written (and synced) before the row
    /// is touched, so a crash leaves either the old row or the new one.
    pub(crate) fn migrate_outbox_snapshots(&mut self) -> Result<(), AppError> {
        loop {
            let pending: Option<(String, Vec<u8>)> = self
                .db
                .query_row(
                    "SELECT id, mime FROM outbox
                     WHERE mime IS NOT NULL ORDER BY created_at, id LIMIT 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((id, mime)) = pending else {
                return Ok(());
            };
            let blob = self.blobs.put(&mime)?;
            self.db.execute(
                "UPDATE outbox SET snapshot_hash = ?2, snapshot_size = ?3, mime = NULL
                 WHERE id = ?1",
                params![
                    id,
                    blob.sha256,
                    i64::try_from(blob.size).unwrap_or(i64::MAX)
                ],
            )?;
        }
    }

    /// Fills the Sent-list fields of accepted items queued before migration 18
    /// from their snapshot (sending.md section 9.2). Rows whose snapshot is
    /// released are left alone: they are not shown. A snapshot that cannot be
    /// read or parsed gets an empty excerpt so it is not retried at every
    /// start. Idempotent: only rows still missing a field are visited.
    pub(crate) fn backfill_outbox_list_fields(&mut self) -> Result<(), AppError> {
        let pending: Vec<(String, String, i64, String)> = self
            .db
            .prepare(
                "SELECT id, snapshot_hash, snapshot_size, message_id FROM outbox
                 WHERE state = 'accepted' AND snapshot_hash IS NOT NULL
                   AND snapshot_released_at IS NULL
                   AND (preview IS NULL OR attachment_count IS NULL)
                 ORDER BY created_at, id",
            )?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        for (id, sha256, size, message_id) in pending {
            let blob = StoredBlob {
                sha256,
                size: u64::try_from(size).unwrap_or(u64::MAX),
            };
            let (preview, count) = self
                .blobs
                .read(&blob)
                .ok()
                .and_then(|raw| crate::mail::render::render(&raw, &message_id).ok())
                .map(|rendered| {
                    (
                        crate::mail::render::preview(rendered.plain_text.as_deref()),
                        rendered.parts.iter().filter(|part| !part.is_inline).count(),
                    )
                })
                .unwrap_or_default();
            self.db.execute(
                "UPDATE outbox SET preview = ?2, attachment_count = ?3
                 WHERE id = ?1 AND (preview IS NULL OR attachment_count IS NULL)",
                params![id, preview, i64::try_from(count).unwrap_or(i64::MAX)],
            )?;
            super::search_index::refresh_local(&self.db, &id)?;
        }
        Ok(())
    }

    pub(crate) fn draft_locked(&self, draft_id: &str) -> Result<bool, AppError> {
        live_for_draft(&self.db, draft_id)
    }

    /// The account's address and sender name as they are now.
    pub(crate) fn account_sender(
        &self,
        account_id: &str,
    ) -> Result<(String, Option<String>), AppError> {
        self.db
            .query_row(
                "SELECT email_address, sender_name FROM accounts WHERE id = ?1",
                [account_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    /// The name the user gave an account in MailX.
    pub(crate) fn account_display_name(
        &self,
        account_id: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT display_name FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The item a mutation id queued, with the canonical form of its request.
    pub(crate) fn outbox_by_mutation(
        &self,
        client_mutation_id: &str,
    ) -> Result<Option<(OutboxItem, String)>, AppError> {
        let found = self
            .db
            .query_row(
                &format!(
                    "SELECT {COLUMNS}, queue_canonical FROM outbox
                     WHERE client_mutation_id = ?1 ORDER BY created_at, id LIMIT 1"
                ),
                [client_mutation_id],
                |row| Ok((parse(row)?, row.get::<_, String>("queue_canonical")?)),
            )
            .optional()?;
        found
            .map(|(item, canonical)| Ok((item?, canonical)))
            .transpose()
    }

    /// Inserts a queued item and, in the same transaction, fails if the draft
    /// already has a live one. The draft is thereby locked.
    fn sent_copy_target(&self, account_id: &str, from: &str) -> Result<SentCopyTarget, AppError> {
        let identities = self.identities_of_account(account_id)?;
        let sender = sender_identity(&identities, from)
            .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?;
        let capabilities = self.account_capabilities(account_id)?;
        let (source, alias_server): (String, bool) = self.db.query_row(
            "SELECT mailbox_source_id,
                    EXISTS(SELECT 1 FROM identity_smtp WHERE identity_id=?2 AND account_id=?1)
             FROM accounts WHERE id=?1",
            params![account_id, sender.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut folder = sender.sent_folder.clone();
        let write = capabilities.supports_sent_copy_append && (folder.is_some() || alias_server);
        if write && folder.is_none() {
            folder = self
                .db
                .query_row(
                    "SELECT id FROM folders WHERE account_id=?1 AND mailbox_source_id=?2
                 AND origin='remote' AND role='sent' AND selectable=1 ORDER BY id LIMIT 1",
                    params![account_id, source],
                    |r| r.get(0),
                )
                .optional()?;
        }
        let (status, error) = match (write, folder.is_some()) {
            (false, _) => (crate::SentCopyStatus::NotNeeded, None),
            (true, true) => (crate::SentCopyStatus::Pending, None),
            (true, false) => (crate::SentCopyStatus::Failed, Some("noFolder")),
        };
        Ok(SentCopyTarget {
            source,
            folder,
            status,
            error,
        })
    }

    pub(crate) fn insert_outbox(
        &mut self,
        new: &NewOutbox<'_>,
    ) -> Result<(OutboxItem, bool), AppError> {
        let target = self.sent_copy_target(new.account_id, &new.envelope.from)?;
        let tx = self.db.transaction()?;
        if let Some(draft_id) = new.draft_id
            && live_for_draft(&tx, draft_id)?
        {
            return Err(AppError::new(ErrorCode::DraftLocked));
        }
        if let (Some(draft_id), Some(frozen)) = (new.draft_id, new.frozen) {
            let revision: Option<u32> = tx
                .query_row(
                    "SELECT revision FROM drafts WHERE id = ?1",
                    [draft_id],
                    |row| row.get(0),
                )
                .optional()?;
            let ids = {
                let mut statement = tx.prepare(
                    "SELECT id, inline FROM draft_attachments WHERE draft_id = ?1 ORDER BY rowid",
                )?;
                statement
                    .query_map([draft_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    // Inline images the body no longer shows were not frozen.
                    .filter(|(id, inline)| !inline || frozen.attachment_ids.contains(id))
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>()
            };
            // The snapshot is stale: the orphan blob is left for the next cleanup.
            if revision != Some(frozen.revision) || ids != frozen.attachment_ids {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }
        struct DraftThreadMeta {
            kind: String,
            source_email_id: Option<String>,
            in_reply_to: Option<String>,
            references_header: Option<String>,
            detached: bool,
        }
        let (mut outbox_conversation_id, mut outbox_in_reply_to, mut outbox_references) =
            (None, None, None);
        if let Some(draft_id) = new.draft_id {
            let draft_thread: Option<DraftThreadMeta> = tx
                .query_row(
                    "SELECT kind, source_email_id, in_reply_to, references_header, thread_detached
                     FROM drafts WHERE id = ?1",
                    [draft_id],
                    |row| {
                        Ok(DraftThreadMeta {
                            kind: row.get(0)?,
                            source_email_id: row.get(1)?,
                            in_reply_to: row.get(2)?,
                            references_header: row.get(3)?,
                            detached: row.get(4)?,
                        })
                    },
                )
                .optional()?;
            if let Some(meta) = draft_thread
                && matches!(meta.kind.as_str(), "reply" | "replyAll")
                && !meta.detached
            {
                let trimmed_reply = meta
                    .in_reply_to
                    .as_deref()
                    .map(|id| id.trim().trim_matches(['<', '>']).to_owned())
                    .filter(|id| !id.is_empty());
                let trimmed_refs = meta
                    .references_header
                    .as_deref()
                    .map(|list| {
                        list.split_whitespace()
                            .map(|id| id.trim_matches(['<', '>']))
                            .filter(|id| !id.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .filter(|list| !list.is_empty());
                let state = super::conversations::read_threading_state(&tx)?;
                outbox_conversation_id = super::conversations::resolve_outbox_conversation_id(
                    &tx,
                    new.account_id,
                    meta.source_email_id.as_deref(),
                    new.subject,
                    trimmed_reply.as_deref(),
                    trimmed_refs.as_deref(),
                    Some(new.id),
                    state.policy,
                    state.generation,
                )?;
                outbox_in_reply_to = trimmed_reply;
                outbox_references = trimmed_refs;
            }
        }
        let now = stamp(new.now);
        tx.execute(
            "INSERT INTO outbox (id, draft_id, account_id, client_mutation_id, queue_canonical,
                message_id, snapshot_hash, snapshot_size, envelope, subject, recipients_preview,
                recipient_count, state, not_before, scheduled_at, attempts, first_queued_at, created_at,
                updated_at, preview, attachment_count, copy_folder_id, copy_source_id, copy_status, copy_error,
                conversation_id, in_reply_to, references_header)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?14, ?8, ?9, ?10, ?11, 'queued', ?12, ?21, 0, ?13, ?13, ?13,
                ?15, ?16, ?17, ?18, ?19, ?20, ?22, ?23, ?24)",
            params![
                new.id,
                new.draft_id,
                new.account_id,
                new.client_mutation_id,
                new.canonical,
                new.message_id,
                new.snapshot.sha256,
                encode(new.envelope)?,
                new.subject,
                encode(&new.recipients_preview)?,
                new.envelope.explicit_recipient_count.unwrap_or(new.envelope.recipients.len()) as i64,
                stamp(new.not_before),
                now,
                i64::try_from(new.snapshot.size).unwrap_or(i64::MAX),
                new.preview,
                i64::from(new.attachment_count),
                target.folder, target.source, super::enum_name(&target.status)?, target.error,
                new.scheduled_at.map(stamp),
                outbox_conversation_id,
                outbox_in_reply_to,
                outbox_references,
            ],
        )?;
        if target.status == crate::SentCopyStatus::Pending {
            Self::freeze_copy_mailbox(&tx, new.id)?;
        }
        if let Some(draft_id) = new.draft_id {
            // A re-queue supersedes this draft's earlier failed or canceled tries.
            release_snapshots(&tx, draft_id, &now)?;
        }
        // Auto-close awakened snoozes on the replied-to message and overdue reply
        // watches on earlier messages in the same thread for immediate sends.
        // Scheduled sends defer auto-resolution until actual delivery (`accept_in`)
        // so canceling a scheduled send never prematurely clears thread reminders.
        let resolved_reminder = if new.scheduled_at.is_none() {
            super::reply_watches::resolve_on_user_reply_in_tx(
                &tx,
                new.account_id,
                new.message_id,
                outbox_conversation_id.as_deref(),
                outbox_in_reply_to.as_deref(),
                outbox_references.as_deref(),
            )?
        } else {
            false
        };
        if let Some(watch_until) = new.watch_reply_until {
            let watch_due = stamp(watch_until);
            super::reply_watches::upsert_for_outbox_in_tx(
                &tx,
                new.account_id,
                new.message_id,
                new.id,
                &now,
                &watch_due,
            )?;
        }
        let item = item_in(&tx, new.id)?;
        tx.commit()?;
        Ok((item, resolved_reminder))
    }

    /// Called inside the transaction that assigned the local destination ID.
    pub(crate) fn freeze_copy_mailbox(db: &rusqlite::Connection, id: &str) -> Result<(), AppError> {
        db.execute(
            "UPDATE outbox SET (copy_remote_name, copy_target_uid_validity) = (
               SELECT f.remote_name, COALESCE(NULLIF(f.uid_validity,0), NULLIF(c.uid_validity,0))
               FROM folders f LEFT JOIN folder_sync_cursors c ON c.folder_id=f.id
               WHERE f.id=outbox.copy_folder_id AND f.account_id=outbox.account_id
                 AND f.mailbox_source_id=outbox.copy_source_id)
             WHERE id=?1 AND copy_remote_name IS NULL",
            [id],
        )?;
        Ok(())
    }

    /// Recheck frozen sent-copy destination by id, source, and generation.
    pub(crate) fn verify_sent_copy_target(
        &self,
        id: &str,
        observed_validity: Option<u32>,
    ) -> Result<Result<String, &'static str>, AppError> {
        let row = self
            .db
            .query_row(
                "SELECT o.account_id, o.copy_folder_id, o.copy_source_id IS a.mailbox_source_id,
                        f.remote_name, o.copy_remote_name, o.copy_target_uid_validity,
                        COALESCE(NULLIF(f.uid_validity,0), NULLIF(c.uid_validity,0))
                 FROM outbox o JOIN accounts a ON a.id=o.account_id
                 LEFT JOIN folders f ON f.id=o.copy_folder_id AND f.account_id=a.id
                     AND f.mailbox_source_id=o.copy_source_id AND f.origin='remote'
                     AND f.selectable=1 AND f.role NOT IN ('trash','junk')
                 LEFT JOIN folder_sync_cursors c ON c.folder_id=f.id
                 WHERE o.id=?1 AND o.state='accepted' AND o.copy_status='pending'",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<u32>>(5)?,
                        row.get::<_, Option<u32>>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            account_id,
            folder_id,
            same_source,
            name,
            frozen_name,
            frozen_validity,
            cached_validity,
        )) = row
        else {
            return Ok(Err("folderUnavailable"));
        };
        let supports_append = self
            .account_capabilities(&account_id)?
            .supports_sent_copy_append;
        if !supports_append || !same_source {
            return Ok(Err("sourceChanged"));
        }
        if folder_id.is_none() {
            return Ok(Err("noFolder"));
        }
        let Some(name) = name else {
            return Ok(Err("folderUnavailable"));
        };
        let generation = frozen_validity.or(cached_validity).or(observed_validity);
        if frozen_name.as_ref().is_some_and(|frozen| frozen != &name)
            || cached_validity.is_some_and(|v| Some(v) != generation)
            || observed_validity.is_some_and(|v| Some(v) != generation)
        {
            return Ok(Err("folderUnavailable"));
        }
        if frozen_name.is_none() || frozen_validity != generation {
            self.db.execute(
                "UPDATE outbox SET copy_remote_name=?2, copy_target_uid_validity=?3 WHERE id=?1",
                params![id, name, generation],
            )?;
        }
        Ok(Ok(name))
    }

    pub(crate) fn outbox_read(&self, id: &str) -> Result<OutboxItem, AppError> {
        item_in(&self.db, id)
    }

    /// EWS saves the copy in the same CreateItem request as delivery. Resolve
    /// the frozen local ID to its remote ID while the send plan is being built.
    pub(crate) fn ews_saved_folder(
        &self,
        account_id: &str,
        item_id: &str,
    ) -> Result<Option<String>, AppError> {
        let (same_source, selected, remote): (bool, bool, Option<String>) = self.db.query_row(
            "SELECT o.copy_source_id IS NULL OR o.copy_source_id=a.mailbox_source_id,
                    o.copy_folder_id IS NOT NULL, f.remote_name
             FROM outbox o JOIN accounts a ON a.id=o.account_id
             LEFT JOIN folders f ON f.id=o.copy_folder_id AND f.account_id=a.id
               AND f.mailbox_source_id=o.copy_source_id AND f.mailbox_source_id=a.mailbox_source_id
               AND f.selectable=1 AND f.role NOT IN ('trash','junk')
             WHERE o.account_id=?1 AND o.id=?2",
            params![account_id, item_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if selected && !same_source {
            return Err(AppError::new(ErrorCode::SenderUnavailable));
        }
        if selected && remote.is_none() {
            return Err(AppError::validation("sentFolder"));
        }
        Ok(remote)
    }

    /// Newest first. Without `include_all`: items still needing attention or
    /// time, including outstanding writes for accepted mail.
    pub(crate) fn list_outbox(
        &self,
        account_id: Option<&str>,
        include_all: bool,
    ) -> Result<Vec<OutboxItem>, AppError> {
        let mut statement = self.db.prepare(&format!(
            "SELECT {COLUMNS} FROM outbox
             WHERE (?1 IS NULL OR account_id = ?1)
               AND (?2 OR state IN ('queued', 'sending')
                    OR (state = 'failed' AND snapshot_released_at IS NULL)
                    OR (state = 'accepted' AND copy_status IN ('pending','failed'))
                    OR (state = 'unknown' AND resolution IS NULL))
             ORDER BY created_at DESC, id DESC"
        ))?;
        let rows = statement
            .query_map(params![account_id, include_all], parse)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().collect()
    }

    /// Scope and state filtering happen before keyset pagination.
    pub(crate) fn list_outbox_page(
        &self,
        account_ids: Option<&[String]>,
        states: Option<&[OutboxState]>,
        before: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Vec<OutboxItem>, AppError> {
        let accounts = account_ids.map(|ids| encode(&ids)).transpose()?;
        let states = states.map(|states| encode(&states)).transpose()?;
        let mut statement = self.db.prepare(&format!(
            "SELECT {COLUMNS} FROM outbox
             WHERE (?1 IS NULL OR account_id IN (SELECT value FROM json_each(?1)))
               AND ((?2 IS NULL AND (state IN ('queued', 'sending')
                    OR (state = 'failed' AND snapshot_released_at IS NULL)
                    OR (state = 'accepted' AND copy_status IN ('pending','failed'))
                    OR (state = 'unknown' AND resolution IS NULL)))
                    OR state IN (SELECT value FROM json_each(?2)))
               AND (?3 IS NULL OR (created_at, id) < (?3, ?4))
             ORDER BY created_at DESC, id DESC LIMIT ?5"
        ))?;
        let rows = statement
            .query_map(
                params![
                    accounts,
                    states,
                    before.map(|b| b.0),
                    before.map(|b| b.1),
                    limit
                ],
                parse,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().collect()
    }

    /// Fails queued items whose envelope sender is no longer the account's
    /// address (sending.md section 5, `accountChanged`).
    pub(crate) fn fail_changed_sender(
        &mut self,
        account_id: &str,
        identities: &[SenderIdentity],
        now: DateTime<Utc>,
    ) -> Result<Vec<Changed>, AppError> {
        let tx = self.db.transaction()?;
        let queued = {
            let mut statement = tx.prepare(
                "SELECT id, envelope FROM outbox WHERE account_id = ?1 AND state = 'queued'",
            )?;
            statement
                .query_map([account_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut changed = Vec::new();
        for (id, envelope) in queued {
            let envelope: SmtpEnvelope = decode(&envelope)?;
            if sender_identity(identities, &envelope.from).is_some() {
                continue;
            }
            let error = OutboxError::reason("accountChanged");
            let rows = tx.execute(
                "UPDATE outbox SET state = 'failed', next_attempt_at = NULL, last_error = ?2,
                    updated_at = ?3 WHERE id = ?1 AND state = 'queued'",
                params![id, encode(&error)?, stamp(now)],
            )?;
            if rows == 1 {
                let item = item_in(&tx, &id)?;
                let draft = unlocked(&item);
                changed.push(Changed::plain(item, draft));
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Takes the earliest due queued item into `sending`, or says when to look
    /// again. Only a still-`queued` row can be taken.
    /// Whether `claim_next` at `now` would find a message to send.
    pub(crate) fn has_due_outbox(
        &self,
        account_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, AppError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox
             WHERE account_id = ?1 AND state = 'queued' AND not_before <= ?2
               AND (next_attempt_at IS NULL OR next_attempt_at <= ?2))",
            params![account_id, stamp(now)],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn claim_next(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
        only_item: Option<&str>,
    ) -> Result<(Claim, Option<Changed>), AppError> {
        let tx = self.db.transaction()?;
        let stamp_now = stamp(now);
        loop {
            let due: Option<String> = tx
                .query_row(
                    "SELECT id FROM outbox
                     WHERE account_id = ?1 AND state = 'queued' AND not_before <= ?2
                       AND (next_attempt_at IS NULL OR next_attempt_at <= ?2) AND (?3 IS NULL OR id=?3)
                     ORDER BY COALESCE(next_attempt_at, not_before), created_at, id LIMIT 1",
                    params![account_id, stamp_now, only_item],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(id) = due else {
                let next: Option<String> = tx.query_row(
                    "SELECT MIN(MAX(not_before, COALESCE(next_attempt_at, not_before)))
                     FROM outbox WHERE account_id = ?1 AND state = 'queued'",
                    [account_id],
                    |row| row.get(0),
                )?;
                let next = next.and_then(|text| crate::send::clock::parse_stamp(&text));
                return Ok((Claim::Wait(next), None));
            };
            let rows = tx.execute(
                "UPDATE outbox SET state = 'sending', attempts = attempts + 1,
                    next_attempt_at = NULL, retry_started_at = COALESCE(retry_started_at, ?2), updated_at = ?2
                 WHERE id = ?1 AND state = 'queued'",
                params![id, stamp_now],
            )?;
            if rows == 0 {
                continue;
            }
            let (hash, size, envelope): (Option<String>, Option<i64>, String) = tx.query_row(
                "SELECT snapshot_hash, snapshot_size, envelope FROM outbox WHERE id = ?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let item = item_in(&tx, &id)?;
            let retry_started: String = tx.query_row(
                "SELECT retry_started_at FROM outbox WHERE id=?1",
                [&id],
                |row| row.get(0),
            )?;
            let retry_started_at = crate::send::clock::parse_stamp(&retry_started).unwrap_or(now);
            tx.commit()?;
            let changed = Changed::plain(item.clone(), None);
            return Ok((
                Claim::Job(Box::new(ClaimedJob {
                    item,
                    retry_started_at,
                    snapshot: hash
                        .zip(size.and_then(|size| u64::try_from(size).ok()))
                        .map(|(sha256, size)| StoredBlob { sha256, size }),
                    blobs: self.blobs.clone(),
                    envelope: decode(&envelope)?,
                })),
                Some(changed),
            ));
        }
    }

    /// Persists that the message body is about to be written. Must be durable
    /// before the first body byte is sent.
    pub(crate) fn mark_data_started(&self, id: &str, now: DateTime<Utc>) -> Result<(), AppError> {
        let rows = super::migrations::with_durable_synchronous_ref(&self.db, |db| {
            Ok(db.execute(
                "UPDATE outbox SET data_started_at = ?2, updated_at = ?2
                 WHERE id = ?1 AND state = 'sending'",
                params![id, stamp(now)],
            )?)
        })?;
        if rows == 1 {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::Conflict))
        }
    }

    /// `sending` back to `queued`, to be tried again at `at`.
    pub(crate) fn requeue(
        &self,
        id: &str,
        at: DateTime<Utc>,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.finish_sending(id, now, |tx| {
            tx.execute(
                "UPDATE outbox SET state = 'queued', next_attempt_at = ?2, last_error = ?3,
                    updated_at = ?4 WHERE id = ?1 AND state = 'sending'",
                params![id, stamp(at), encode(error)?, stamp(now)],
            )
            .map_err(Into::into)
        })
    }

    pub(crate) fn fail(
        &self,
        id: &str,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.finish_sending(id, now, |tx| {
            tx.execute(
                "UPDATE outbox SET state = 'failed', next_attempt_at = NULL, last_error = ?2,
                    updated_at = ?3 WHERE id = ?1 AND state = 'sending'",
                params![id, encode(error)?, stamp(now)],
            )
            .map_err(Into::into)
        })
        .map(|changed| {
            changed.map(|mut changed| {
                changed.draft = unlocked(&changed.item);
                changed
            })
        })
    }

    pub(crate) fn mark_unknown(
        &self,
        id: &str,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.finish_sending(id, now, |tx| {
            tx.execute(
                "UPDATE outbox SET state = 'unknown', next_attempt_at = NULL, last_error = ?2,
                    updated_at = ?3 WHERE id = ?1 AND state = 'sending'",
                params![id, encode(error)?, stamp(now)],
            )
            .map_err(Into::into)
        })
    }

    /// `accepted`: the row becomes the local Sent copy and the draft is deleted
    /// in the same transaction. Must be durable so power loss after SMTP 250 OK
    /// does not revert an already-delivered message back to `unknown`.
    pub(crate) fn accept(
        &self,
        id: &str,
        reply: &ServerReplyInfo,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        super::migrations::with_durable_synchronous_ref(&self.db, |db| {
            let tx = db.unchecked_transaction()?;
            let changed = accept_in(&tx, id, Some(reply), now, "sending")?;
            tx.commit()?;
            Ok(changed)
        })
    }

    fn finish_sending(
        &self,
        id: &str,
        _now: DateTime<Utc>,
        update: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<usize, AppError>,
    ) -> Result<Option<Changed>, AppError> {
        let tx = self.db.unchecked_transaction()?;
        if update(&tx)? == 0 {
            // The row vanished (account deleted) or is no longer ours.
            return Ok(None);
        }
        let item = item_in(&tx, id)?;
        tx.commit()?;
        Ok(Some(Changed::plain(item, None)))
    }

    /// `queued` to `canceled`. The only way out of `queued` besides the worker's
    /// own guarded claim; a loser sees why.
    pub(crate) fn cancel_queued(&self, id: &str, now: DateTime<Utc>) -> Result<Changed, AppError> {
        let tx = self.db.unchecked_transaction()?;
        let rows = tx.execute(
            "UPDATE outbox SET state = 'canceled', next_attempt_at = NULL, updated_at = ?2
             WHERE id = ?1 AND state = 'queued'",
            params![id, stamp(now)],
        )?;
        let item = item_in(&tx, id)?;
        if rows == 0 {
            return Err(AppError::new(if item.state == OutboxState::Sending {
                ErrorCode::AlreadySending
            } else {
                ErrorCode::Conflict
            }));
        }
        super::reply_watches::clear_orphaned_for_outbox(
            &tx,
            &item.account_id,
            &item.message_id,
            &item.id,
        )?;
        tx.commit()?;
        let draft = unlocked(&item);
        Ok(Changed::plain(item, draft))
    }

    /// "Delete" on a `failed` item in the outbox: removes it and the draft
    /// behind it, with the draft's other failed and canceled items. An item
    /// whose draft is already gone is removed alone. `draftLocked` when the
    /// draft has been queued again; `conflict` when the item is not failed.
    /// Returns the draft deletion to announce, if there was a draft.
    pub(crate) fn delete_failed(&self, id: &str) -> Result<Option<DraftChanged>, AppError> {
        let tx = self.db.unchecked_transaction()?;
        let item = item_in(&tx, id)?;
        if item.state != OutboxState::Failed {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let mut draft = None;
        match &item.draft_id {
            Some(draft_id) => {
                if live_for_draft(&tx, draft_id)? {
                    return Err(AppError::new(ErrorCode::DraftLocked));
                }
                let released: bool = tx.query_row(
                    "SELECT snapshot_released_at IS NOT NULL FROM outbox WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )?;
                if released {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                if delete_draft_and_dead_sends(&tx, draft_id)? {
                    draft = Some(DraftChanged {
                        draft_id: draft_id.clone(),
                        account_id: item.account_id.clone(),
                        change: DraftChange::Deleted,
                    });
                }
            }
            None => {
                tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
            }
        }
        super::reply_watches::clear_orphaned_for_outbox(
            &tx,
            &item.account_id,
            &item.message_id,
            &item.id,
        )?;
        tx.commit()?;
        Ok(draft)
    }

    /// Atomically deletes an unsent (`queued` or `failed`) item from the outbox
    /// together with its draft and snapshots. Fails with `alreadySending` if
    /// the worker already claimed it, `conflict` for other states. Returns the
    /// draft deletion to announce and, when a queued row was removed, the
    /// account id so the caller can wake its worker.
    pub(crate) fn delete_unsent(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Option<DraftChanged>, Option<String>), AppError> {
        let tx = self.db.unchecked_transaction()?;
        let item = item_in(&tx, id)?;
        let stamped = stamp(now);
        let was_queued = match item.state {
            OutboxState::Sending => return Err(AppError::new(ErrorCode::AlreadySending)),
            OutboxState::Queued => {
                let rows = tx.execute(
                    "UPDATE outbox SET state = 'canceled', next_attempt_at = NULL, updated_at = ?2
                     WHERE id = ?1 AND state = 'queued'",
                    params![id, stamped],
                )?;
                if rows == 0 {
                    let latest = item_in(&tx, id)?;
                    return Err(AppError::new(if latest.state == OutboxState::Sending {
                        ErrorCode::AlreadySending
                    } else {
                        ErrorCode::Conflict
                    }));
                }
                true
            }
            OutboxState::Failed => false,
            _ => return Err(AppError::new(ErrorCode::Conflict)),
        };
        let mut draft = None;
        match &item.draft_id {
            Some(draft_id) => {
                if live_for_draft(&tx, draft_id)? {
                    return Err(AppError::new(ErrorCode::DraftLocked));
                }
                if !was_queued {
                    let released: bool = tx.query_row(
                        "SELECT snapshot_released_at IS NOT NULL FROM outbox WHERE id = ?1",
                        [id],
                        |row| row.get(0),
                    )?;
                    if released {
                        return Err(AppError::new(ErrorCode::Conflict));
                    }
                }
                if delete_draft_and_dead_sends(&tx, draft_id)? {
                    draft = Some(DraftChanged {
                        draft_id: draft_id.clone(),
                        account_id: item.account_id.clone(),
                        change: DraftChange::Deleted,
                    });
                }
            }
            None => {
                if let Some(hash) = tx
                    .query_row(
                        "SELECT snapshot_hash FROM outbox WHERE id = ?1",
                        [id],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten()
                {
                    super::bodies::retire_blob_hashes(
                        &tx,
                        [hash.as_str()],
                        "delete_unsent_outbox",
                        &stamped,
                    )?;
                }
                tx.execute("DELETE FROM outbox WHERE id = ?1", [id])?;
            }
        }
        super::reply_watches::clear_orphaned_for_outbox(
            &tx,
            &item.account_id,
            &item.message_id,
            &item.id,
        )?;
        tx.commit()?;
        Ok((draft, was_queued.then_some(item.account_id)))
    }

    /// Reads the item and, when a scheduled item has not been attempted yet,
    /// its snapshot so the caller can rewrite the `Date` header outside the
    /// store lock before calling [`Self::commit_send_now`].
    pub(crate) fn send_now_snapshot(
        &self,
        id: &str,
    ) -> Result<(OutboxItem, Option<(StoredBlob, BlobStore)>), AppError> {
        let item = item_in(&self.db, id)?;
        if item.state == OutboxState::Sending {
            return Err(AppError::new(ErrorCode::AlreadySending));
        }
        if item.state != OutboxState::Queued {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let snapshot = if item.scheduled_at.is_some() && item.attempts == 0 {
            let (hash, size): (Option<String>, Option<i64>) = self.db.query_row(
                "SELECT snapshot_hash, snapshot_size FROM outbox WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            hash.zip(size.and_then(|size| u64::try_from(size).ok()))
                .map(|(sha256, size)| (StoredBlob { sha256, size }, self.blobs.clone()))
        } else {
            None
        };
        Ok((item, snapshot))
    }

    /// Moves a `queued` item to be due immediately, clearing `scheduled_at` and
    /// `next_attempt_at` and optionally swapping in an updated snapshot blob.
    pub(crate) fn commit_send_now(
        &self,
        id: &str,
        new_snapshot: Option<&StoredBlob>,
        now: DateTime<Utc>,
    ) -> Result<OutboxItem, AppError> {
        let tx = self.db.unchecked_transaction()?;
        let stamped = stamp(now);
        let old_hash: Option<String> = tx
            .query_row(
                "SELECT snapshot_hash FROM outbox WHERE id = ?1 AND state = 'queued'",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        let new_hash = new_snapshot.map(|blob| blob.sha256.as_str());
        let new_size = new_snapshot.map(|blob| i64::try_from(blob.size).unwrap_or(i64::MAX));
        let rows = tx.execute(
            "UPDATE outbox SET not_before = ?2, scheduled_at = NULL, next_attempt_at = NULL,
                snapshot_hash = COALESCE(?3, snapshot_hash),
                snapshot_size = COALESCE(?4, snapshot_size),
                retry_started_at = CASE WHEN attempts > 0 THEN ?2 ELSE NULL END,
                authorization_blocked_at = CASE WHEN authorization_blocked_at IS NOT NULL THEN ?2 ELSE NULL END,
                updated_at = ?2
             WHERE id = ?1 AND state = 'queued'",
            params![id, stamped, new_hash, new_size],
        )?;
        let item = item_in(&tx, id)?;
        if rows == 0 {
            return Err(AppError::new(if item.state == OutboxState::Sending {
                ErrorCode::AlreadySending
            } else {
                ErrorCode::Conflict
            }));
        }
        if let (Some(old), Some(new)) = (old_hash.as_deref(), new_hash)
            && old != new
        {
            super::bodies::retire_blob_hashes(&tx, [old], "send_now_rewrite_date", &stamped)?;
        }
        tx.commit()?;
        Ok(item)
    }

    /// Replaces the MIME snapshot of an in-flight pre-DATA `sending` item
    /// (used when an overdue scheduled send refreshes its `Date` header).
    pub(crate) fn refresh_sending_snapshot(
        &self,
        id: &str,
        new_snapshot: &StoredBlob,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let tx = self.db.unchecked_transaction()?;
        let stamped = stamp(now);
        let old_hash: Option<String> = tx
            .query_row(
                "SELECT snapshot_hash FROM outbox
                 WHERE id = ?1 AND state = 'sending' AND data_started_at IS NULL",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let rows = tx.execute(
            "UPDATE outbox SET snapshot_hash = ?2, snapshot_size = ?3, updated_at = ?4
             WHERE id = ?1 AND state = 'sending' AND data_started_at IS NULL",
            params![
                id,
                new_snapshot.sha256,
                i64::try_from(new_snapshot.size).unwrap_or(i64::MAX),
                stamped,
            ],
        )?;
        if rows == 0 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if let Some(old) = old_hash.as_deref()
            && old != new_snapshot.sha256
        {
            super::bodies::retire_blob_hashes(
                &tx,
                [old],
                "overdue_schedule_rewrite_date",
                &stamped,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// "Delete" on a local Sent copy (sending.md section 9.4): hides the item
    /// and releases its snapshot like a server match does, but keeps
    /// `server_copy_message_id` empty. `None` when it was already removed;
    /// `notFound` when the item is not an accepted, unmatched local copy.
    pub(crate) fn remove_local_copy(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        let tx = self.db.unchecked_transaction()?;
        let stamped = stamp(now);
        let releasing_hash: Option<String> = tx
            .query_row(
                "SELECT snapshot_hash FROM outbox
                 WHERE id = ?1 AND state = 'accepted' AND server_copy_message_id IS NULL
                   AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
                   AND copy_status NOT IN ('pending','failed')",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        let rows = tx.execute(
            "UPDATE outbox SET deleted_locally_at = ?2,
                    snapshot_hash = CASE WHEN copy_status IN ('pending','failed') THEN snapshot_hash END,
                    snapshot_size = CASE WHEN copy_status IN ('pending','failed') THEN snapshot_size END,
                    snapshot_released_at = CASE WHEN copy_status NOT IN ('pending','failed') THEN ?2 END,
                    updated_at = ?2
             WHERE id = ?1 AND state = 'accepted' AND server_copy_message_id IS NULL
               AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL",
            params![id, stamped],
        )?;
        if rows > 0 {
            if let Some(hash) = releasing_hash.as_deref() {
                super::bodies::retire_blob_hashes(&tx, [hash], "remove_local_sent_copy", &stamped)?;
            }
            super::search_index::remove_local(&tx, id)?;
            let item = item_in(&tx, id)?;
            super::reply_watches::clear_orphaned_for_outbox(
                &tx,
                &item.account_id,
                &item.message_id,
                &item.id,
            )?;
        }
        if rows == 0 {
            let removed: Option<bool> = tx
                .query_row(
                    "SELECT state = 'accepted' AND server_copy_message_id IS NULL
                            AND deleted_locally_at IS NOT NULL
                     FROM outbox WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            return if removed == Some(true) {
                Ok(None)
            } else {
                Err(AppError::new(ErrorCode::NotFound))
            };
        }
        let item = item_in(&tx, id)?;
        tx.commit()?;
        Ok(Some(Changed::plain(item, None)))
    }

    /// Clears the backoff wait of a queued item.
    pub(crate) fn retry_now(&self, id: &str, now: DateTime<Utc>) -> Result<OutboxItem, AppError> {
        let tx = self.db.unchecked_transaction()?;
        let rows = tx.execute(
            "UPDATE outbox SET next_attempt_at = NULL,
                retry_started_at = CASE WHEN attempts > 0 THEN ?2 ELSE NULL END,
                authorization_blocked_at = CASE WHEN authorization_blocked_at IS NOT NULL THEN ?2 ELSE NULL END,
                updated_at = ?2
             WHERE id = ?1 AND state = 'queued'",
            params![id, stamp(now)],
        )?;
        let item = item_in(&tx, id)?;
        if rows == 0 {
            return Err(AppError::new(if item.state == OutboxState::Sending {
                ErrorCode::AlreadySending
            } else {
                ErrorCode::Conflict
            }));
        }
        tx.commit()?;
        Ok(item)
    }

    /// Startup recovery. `sending` without a body-start mark proves the server
    /// got nothing: back to `queued`, and that try does not count. With the
    /// mark the server may have the message: `unknown`.
    pub(crate) fn recover_outbox(&mut self, now: DateTime<Utc>) -> Result<Vec<Changed>, AppError> {
        let tx = self.db.transaction()?;
        let stale = {
            let mut statement = tx.prepare("SELECT id FROM outbox WHERE state = 'sending'")?;
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut changed = Vec::new();
        for id in stale {
            let interrupted = OutboxError::reason("interrupted");
            tx.execute(
                "UPDATE outbox SET
                    state = CASE WHEN data_started_at IS NULL THEN 'queued' ELSE 'unknown' END,
                    attempts = CASE WHEN data_started_at IS NULL
                        THEN MAX(attempts - 1, 0) ELSE attempts END,
                    retry_started_at = CASE WHEN data_started_at IS NULL AND attempts <= 1
                        THEN NULL ELSE retry_started_at END,
                    last_error = CASE WHEN data_started_at IS NULL THEN last_error ELSE ?2 END,
                    next_attempt_at = NULL, updated_at = ?3
                 WHERE id = ?1 AND state = 'sending'",
                params![id, encode(&interrupted)?, stamp(now)],
            )?;
            changed.push(Changed::plain(item_in(&tx, &id)?, None));
        }
        // Shift active retry windows forward by offline downtime so closing
        // MailX across days does not burn the 24-hour active retry budget.
        let retrying: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, retry_started_at, updated_at FROM outbox
                 WHERE state = 'queued' AND retry_started_at IS NOT NULL",
            )?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (id, started_raw, updated_raw) in retrying {
            if let (Some(started), Some(updated)) = (
                crate::send::clock::parse_stamp(&started_raw),
                crate::send::clock::parse_stamp(&updated_raw),
            ) {
                let downtime = (now - updated).max(chrono::Duration::zero());
                if downtime > chrono::Duration::zero() {
                    tx.execute(
                        "UPDATE outbox SET retry_started_at = ?2, updated_at = ?3
                         WHERE id = ?1 AND state = 'queued'",
                        params![id, stamp(started + downtime), stamp(now)],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Declares an `unknown` item delivered.
    pub(crate) fn mark_sent(
        &mut self,
        id: &str,
        mutation_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Changed, AppError> {
        let tx = self.db.transaction()?;
        let item = item_in(&tx, id)?;
        if item.state != OutboxState::Unknown || item.resolution.is_some() {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let changed = accept_in(&tx, id, None, now, "unknown")?
            .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
        tx.execute(
            "UPDATE outbox SET resolution = 'markedSent', resolution_mutation_id = ?2 WHERE id = ?1",
            params![id, mutation_id],
        )?;
        let item = item_in(&tx, id)?;
        tx.commit()?;
        Ok(Changed {
            item,
            draft: changed.draft,
            marked_source_emails: changed.marked_source_emails,
            queued_flag_writeback: changed.queued_flag_writeback,
        })
    }

    /// Queues a new attempt for an `unknown` item: same Message-ID, same bytes.
    /// The old row is marked `resent` and points at the new one.
    pub(crate) fn resend_unknown(
        &mut self,
        id: &str,
        mutation_id: &str,
        new_id: &str,
        canonical: &str,
        now: DateTime<Utc>,
    ) -> Result<Changed, AppError> {
        let tx = self.db.transaction()?;
        let old = item_in(&tx, id)?;
        if old.state != OutboxState::Unknown || old.resolution.is_some() {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let stamp_now = stamp(now);
        tx.execute(
            "INSERT INTO outbox (id, draft_id, account_id, client_mutation_id, queue_canonical,
                message_id, snapshot_hash, snapshot_size, envelope, subject, recipients_preview,
                recipient_count, state, not_before, attempts, first_queued_at, created_at,
                updated_at, copy_folder_id, copy_source_id, copy_status, copy_error,
                copy_remote_name, copy_target_uid_validity, conversation_id, in_reply_to,
                references_header)
             SELECT ?2, draft_id, account_id, ?3, ?4, message_id, snapshot_hash, snapshot_size,
                    envelope, subject,
                    recipients_preview, recipient_count, 'queued', ?5, 0, ?5, ?5, ?5,
                    copy_folder_id, copy_source_id, copy_status, copy_error,
                    copy_remote_name, copy_target_uid_validity, conversation_id, in_reply_to,
                    references_header
             FROM outbox WHERE id = ?1",
            params![id, new_id, mutation_id, canonical, stamp_now],
        )?;
        tx.execute(
            "UPDATE outbox SET resolution = 'resent', resolution_mutation_id = ?2,
                superseded_by = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, mutation_id, new_id, stamp_now],
        )?;
        // A resend is the same frozen message. Move only its exact tags,
        // notification history and explicit choices to its successor.
        for table in [
            "message_tags",
            "message_reply_watches",
            "organization_decisions",
        ] {
            tx.prepare_cached(&format!("UPDATE OR IGNORE {table} SET archive_key='o:'||?3
                WHERE account_id=?1 AND mailbox_source_id=(SELECT mailbox_source_id FROM accounts WHERE id=?1)
                  AND archive_key='o:'||?2"))?
                .execute(params![old.account_id, id, new_id])?;
        }
        super::organization::adopt_sent(&tx, &old.account_id, new_id, &old.message_id, None)?;
        let item = item_in(&tx, new_id)?;
        tx.commit()?;
        Ok(Changed::plain(item, None))
    }

    /// Replays a resolution: the item a settled `unknown` row led to.
    pub(crate) fn resolution_replay(
        &self,
        id: &str,
        mutation_id: &str,
    ) -> Result<Option<OutboxItem>, AppError> {
        let item = item_in(&self.db, id)?;
        let stored: Option<String> = self.db.query_row(
            "SELECT resolution_mutation_id FROM outbox WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        if stored.as_deref() != Some(mutation_id) {
            return Ok(None);
        }
        match &item.superseded_by {
            Some(next) => Ok(Some(item_in(&self.db, next)?)),
            None => Ok(Some(item)),
        }
    }
}

/// Shared by `accept` and `mark_sent`: state change, server reply, draft delete.
fn accept_in(
    tx: &rusqlite::Connection,
    id: &str,
    reply: Option<&ServerReplyInfo>,
    now: DateTime<Utc>,
    from: &str,
) -> Result<Option<Changed>, AppError> {
    let before = item_in(tx, id)?;
    let stamp_now = stamp(now);
    let rows = tx.execute(
        "UPDATE outbox SET state = 'accepted', accepted_at = ?3, server_reply = ?4,
            next_attempt_at = NULL, last_error = NULL, updated_at = ?3
         WHERE id = ?1 AND state = ?2",
        params![id, from, stamp_now, reply.map(encode).transpose()?],
    )?;
    if rows == 0 {
        return Ok(None);
    }
    super::organization::adopt_sent(tx, &before.account_id, id, &before.message_id, None)?;
    reconcile_sent_copies(tx, &before.account_id, None, &stamp_now)?;
    if let Ok((conv_id, in_reply_to, references_header)) = tx.query_row(
        "SELECT conversation_id, in_reply_to, references_header FROM outbox WHERE id = ?1",
        [id],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        },
    ) {
        let _ = super::reply_watches::resolve_on_user_reply_in_tx(
            tx,
            &before.account_id,
            &before.message_id,
            conv_id.as_deref(),
            in_reply_to.as_deref(),
            references_header.as_deref(),
        )?;
    }
    super::search_index::refresh_local(tx, id)?;
    let (marked_source_emails, queued_flag_writeback) = match &before.draft_id {
        Some(draft_id) => super::flag_changes::record_accepted_draft_response(
            tx,
            &before.account_id,
            draft_id,
            &stamp_now,
        )?,
        None => (Vec::new(), false),
    };
    let mut draft = None;
    if let Some(draft_id) = &before.draft_id
        && delete_draft_and_dead_sends(tx, draft_id)?
    {
        draft = Some(DraftChanged {
            draft_id: draft_id.clone(),
            account_id: before.account_id.clone(),
            change: DraftChange::Deleted,
        });
    }
    Ok(Some(Changed {
        item: item_in(tx, id)?,
        draft,
        marked_source_emails,
        queued_flag_writeback,
    }))
}
