//! A header sync may discover the destination before the command completes.
//! Check both owners before changing either. A conflict preserves both rows.
use rusqlite::{OptionalExtension, Transaction, params};

use super::settlement::PositionChange;
use crate::{AppError, ErrorCode};

macro_rules! same_gmail_object_sql {
    () => {
        "EXISTS(SELECT 1 FROM message_provider_identities a JOIN message_provider_identities b ON b.message_id=t.id
         WHERE a.message_id=s.id AND a.kind='gmail_message_id' AND b.kind=a.kind AND a.value=b.value
           AND a.conflicted=0 AND b.conflicted=0)"
    };
}

pub(in crate::storage) const COMPATIBLE: &str = concat!(
    "SELECT t.id<>s.id AND t.account_id=s.account_id AND t.mailbox_source_id=s.mailbox_source_id
       AND t.remote_state='present' AND t.sync_link_state='linked' AND t.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND (t.message_id_header IS s.message_id_header OR ",
    same_gmail_object_sql!(),
    ")
       AND (coalesce((SELECT position_version FROM message_versions WHERE message_id=t.id),0)=0 OR ",
    same_gmail_object_sql!(),
    ")
       AND t.body_retention<>'authoritative'
       AND (NOT EXISTS(SELECT 1 FROM flag_changes WHERE message_id=t.id)
            OR (",
    same_gmail_object_sql!(),
    " AND NOT EXISTS(SELECT 1 FROM flag_changes c WHERE c.message_id=t.id AND (c.state<>'pending'
            OR NOT ((c.flag='seen' AND s.is_read=c.wanted)
                 OR (c.flag='flagged' AND s.is_flagged=c.wanted)
                 OR (c.flag='answered' AND s.is_replied=c.wanted)
                 OR (c.flag='forwarded' AND s.is_forwarded=c.wanted))))))
       AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=t.id)
       AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=t.id)
       AND NOT EXISTS(SELECT 1 FROM body_inflight WHERE message_id IN (t.id,s.id))
       AND (",
    same_gmail_object_sql!(),
    " OR NOT EXISTS(SELECT 1 FROM message_bodies a JOIN message_bodies b ON b.message_id=t.id
            WHERE a.message_id=s.id AND (a.raw_sha256<>b.raw_sha256 OR a.raw_size<>b.raw_size
                 OR a.is_partial<>b.is_partial OR a.sanitizer_version<>b.sanitizer_version)))
       AND (t.body_retention<>'pinned' OR EXISTS(SELECT 1 FROM message_bodies b
             WHERE b.message_id=t.id AND b.is_partial=0 AND t.body_state='ready'))
       AND (t.body_state<>'ready' OR EXISTS(SELECT 1 FROM message_bodies WHERE message_id=t.id))
       AND (CASE WHEN ",
    same_gmail_object_sql!(),
    " THEN NOT (EXISTS(SELECT 1 FROM message_action_states WHERE message_id=s.id)
                AND EXISTS(SELECT 1 FROM message_action_states WHERE message_id=t.id))
            ELSE NOT EXISTS(SELECT 1 FROM message_action_states a JOIN message_action_states b
                 ON b.message_id=t.id WHERE a.message_id=s.id AND b.item_key=a.item_key)
             AND NOT EXISTS(SELECT 1 FROM message_action_extractions a JOIN message_action_extractions b
                 ON b.message_id=t.id WHERE a.message_id=s.id) END)
       AND (",
    same_gmail_object_sql!(),
    " OR NOT EXISTS(SELECT 1 FROM message_translations a JOIN message_translations b
            ON b.message_id=t.id WHERE a.message_id=s.id AND b.target_language=a.target_language AND b.include_quotes=a.include_quotes))
       AND (",
    same_gmail_object_sql!(),
    " OR NOT EXISTS(SELECT 1 FROM message_summaries a JOIN message_summaries b
            ON b.message_id=t.id WHERE a.message_id=s.id AND b.style=a.style AND b.language=a.language))
     FROM messages s JOIN messages t ON t.id=?2 WHERE s.id=?1"
);

// Local-id keys cannot follow a replacement through the header. Preserve the
// independently organized row when moving it would change a user decision.
pub(super) fn compatible(
    tx: &Transaction<'_>,
    change: &PositionChange,
    other: &str,
) -> Result<bool, AppError> {
    let ok: bool = tx
        .prepare_cached(COMPATIBLE)?
        .query_row(params![change.message, other], |r| r.get(0))?;
    if !ok {
        return Ok(false);
    }
    use crate::storage::organization::{has_decisions, key};
    let has = |key: &str| has_decisions(tx, &change.account, &change.source, key);
    let target_local = format!("i:{other}");
    if has(&target_local)? {
        return Ok(false);
    }
    let target_key = key(tx, other)?;
    // A surviving record with its own choices must not hide independent
    // choices made on the numbered destination before the receipt arrived.
    if target_key != target_local && has(&target_key)? && has(&format!("i:{}", change.message))? {
        return Ok(false);
    }
    Ok(true)
}

pub(super) fn absorb(
    tx: &Transaction<'_>,
    change: &PositionChange,
    other: &str,
    version: i64,
) -> Result<(), AppError> {
    let id = &change.message;
    crate::storage::organization::keep_local(tx, &change.account, &change.source, id)?;
    // Keep stronger evidence observed by a sync that won the race.
    tx.execute("INSERT INTO message_provider_identities(message_id,account_id,mailbox_source_id,kind,value)
        SELECT ?1,account_id,mailbox_source_id,kind,value FROM message_provider_identities
        WHERE message_id=?2 AND conflicted=0 ON CONFLICT(message_id) DO UPDATE SET kind=excluded.kind,value=excluded.value
        WHERE kind='imap_emailid' AND excluded.kind='gmail_message_id' AND conflicted=0",params![id,other])?;
    let body_meta = |msg_id: &str| -> Result<Option<(String, bool, i64, bool)>, AppError> {
        tx.prepare_cached(
            "SELECT b.raw_sha256, b.is_partial, b.sanitizer_version,
                    (m.body_state = 'ready' AND NOT EXISTS (
                        SELECT 1 FROM message_content_pending mcp WHERE mcp.message_id = m.id
                    ))
             FROM message_bodies b
             JOIN messages m ON m.id = b.message_id
             WHERE b.message_id = ?1",
        )?
        .query_row([msg_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .map_err(AppError::from)
    };
    let s_body = body_meta(id)?;
    let t_body = body_meta(other)?;
    let body_rank =
        |(_, is_partial, ver, usable): &(String, bool, i64, bool)| (*usable, !*is_partial, *ver);
    let take_other_body = match (&s_body, &t_body) {
        (None, Some(_)) => true,
        (Some(s), Some(t)) => body_rank(t) > body_rank(s),
        _ => false,
    };
    let (kept_sha, displaced_sha) = if take_other_body {
        (
            t_body.as_ref().map(|(sha, ..)| sha.as_str()),
            s_body.as_ref().map(|(sha, ..)| sha.as_str()),
        )
    } else {
        (
            s_body.as_ref().map(|(sha, ..)| sha.as_str()),
            t_body.as_ref().map(|(sha, ..)| sha.as_str()),
        )
    };
    if let Some(sha) = displaced_sha
        && !sha.is_empty()
        && Some(sha) != kept_sha
    {
        let retired_at = super::timestamp(chrono::Utc::now());
        tx.prepare_cached(
            "INSERT OR IGNORE INTO blob_retirements (raw_sha256, reason, retired_at)
             VALUES (?1, 'move_absorb', ?2)",
        )?
        .execute(params![sha, retired_at])?;
    }
    if take_other_body {
        tx.execute("DELETE FROM message_bodies WHERE message_id=?1", [id])?;
        tx.execute("DELETE FROM message_parts WHERE message_id=?1", [id])?;
        tx.execute(
            "DELETE FROM message_content_pending WHERE message_id=?1",
            [id],
        )?;
        tx.execute(
            "UPDATE messages SET (body_state,body_failure,offline_failure,list_unsubscribe,preview,preview_state,preview_version,has_attachment)=
             (SELECT body_state,body_failure,offline_failure,list_unsubscribe,preview,preview_state,preview_version,has_attachment
              FROM messages WHERE id=?2) WHERE id=?1",
            params![id, other],
        )?;
        tx.execute(
            "UPDATE message_bodies SET message_id=?1 WHERE message_id=?2",
            params![id, other],
        )?;
        tx.execute(
            "UPDATE message_parts SET message_id=?1 WHERE message_id=?2",
            params![id, other],
        )?;
        tx.execute(
            "UPDATE OR REPLACE message_content_pending SET message_id=?1 WHERE message_id=?2",
            params![id, other],
        )?;
    }
    tx.execute(
        "UPDATE messages SET body_retention='pinned'
         WHERE id=?1 AND body_retention='cache' AND body_state='ready'
           AND NOT EXISTS(SELECT 1 FROM message_content_pending WHERE message_id=?1)
           AND EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1 AND is_partial=0)
           AND EXISTS(SELECT 1 FROM messages WHERE id=?2 AND body_retention='pinned')",
        params![id, other],
    )?;
    tx.prepare_cached(
        "INSERT INTO flag_changes (message_id, flag, wanted, state, attempts, created_at, updated_at, operation_version)
         SELECT ?1, flag, wanted, state, attempts, created_at, updated_at, operation_version
         FROM flag_changes WHERE message_id = ?2
         ON CONFLICT(message_id, flag) DO UPDATE SET
             wanted = excluded.wanted,
             state = excluded.state,
             attempts = excluded.attempts,
             created_at = excluded.created_at,
             updated_at = excluded.updated_at,
             operation_version = excluded.operation_version
         WHERE excluded.operation_version > flag_changes.operation_version",
    )?
    .execute(params![id, other])?;
    for table in ["message_summaries", "message_translations"] {
        tx.prepare_cached(&format!(
            "UPDATE OR IGNORE {table} SET message_id=?1 WHERE message_id=?2"
        ))?
        .execute(params![id, other])?;
    }
    let other_has_action_states: bool = tx
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM message_action_states WHERE message_id=?1)")?
        .query_row([other], |r| r.get(0))?;
    let other_has_action_extraction: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM message_action_extractions WHERE message_id=?1)",
        )?
        .query_row([other], |r| r.get(0))?;
    let self_has_action_extraction: bool = tx
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM message_action_extractions WHERE message_id=?1)",
        )?
        .query_row([id], |r| r.get(0))?;
    if other_has_action_extraction && (other_has_action_states || !self_has_action_extraction) {
        if self_has_action_extraction {
            tx.execute(
                "DELETE FROM message_action_extractions WHERE message_id=?1",
                [id],
            )?;
        }
        tx.prepare_cached(
            "UPDATE message_action_extractions SET message_id=?1 WHERE message_id=?2",
        )?
        .execute(params![id, other])?;
    }
    if other_has_action_states {
        tx.prepare_cached("UPDATE message_action_states SET message_id=?1 WHERE message_id=?2")?
            .execute(params![id, other])?;
    }
    tx.execute(
        "UPDATE drafts SET source_email_id=?1 WHERE source_email_id=?2",
        params![id, other],
    )?;
    let removed = tx.execute(
        "DELETE FROM messages WHERE id=?1 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=?1),0)=?2 AND folder_id=?3 AND uid_validity=?4 AND uid=?5",
        params![other, version, change.to.folder, change.to.generation, change.to.uid],
    )?;
    if removed != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}
