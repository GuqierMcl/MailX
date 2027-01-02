//! A header sync may discover the destination before the command completes.
//! Check both owners before changing either. A conflict preserves both rows.
use rusqlite::{Transaction, params};

use super::settlement::PositionChange;
use crate::{AppError, ErrorCode};

pub(in crate::storage) const COMPATIBLE:&str =
    "SELECT t.id<>s.id AND t.account_id=s.account_id AND t.mailbox_source_id=s.mailbox_source_id
       AND t.remote_state='present' AND t.sync_link_state='linked' AND t.id NOT IN (SELECT message_id FROM message_move_resolutions)
       AND (t.message_id_header IS s.message_id_header OR EXISTS(
         SELECT 1 FROM message_provider_identities a JOIN message_provider_identities b ON b.message_id=t.id
         WHERE a.message_id=s.id AND a.kind='gmail_message_id' AND b.kind=a.kind AND a.value=b.value
           AND a.conflicted=0 AND b.conflicted=0)) AND t.body_retention<>'authoritative'
       AND NOT EXISTS(SELECT 1 FROM flag_changes WHERE message_id=t.id)
       AND NOT EXISTS(SELECT 1 FROM message_moves WHERE message_id=t.id)
       AND NOT EXISTS(SELECT 1 FROM message_deletions WHERE message_id=t.id)
       AND NOT EXISTS(SELECT 1 FROM body_inflight WHERE message_id IN (t.id,s.id))
       AND NOT EXISTS(SELECT 1 FROM message_bodies a JOIN message_bodies b ON b.message_id=t.id
            WHERE a.message_id=s.id AND (a.raw_sha256<>b.raw_sha256 OR a.raw_size<>b.raw_size
                 OR a.is_partial<>b.is_partial OR a.sanitizer_version<>b.sanitizer_version))
       AND (t.body_retention<>'pinned' OR EXISTS(SELECT 1 FROM message_bodies b
             WHERE b.message_id=t.id AND b.is_partial=0 AND t.body_state='ready'))
       AND (t.body_state<>'ready' OR EXISTS(SELECT 1 FROM message_bodies WHERE message_id=t.id))
       AND NOT EXISTS(SELECT 1 FROM message_action_states a JOIN message_action_states b
            ON b.message_id=t.id WHERE a.message_id=s.id AND b.item_key=a.item_key)
       AND NOT EXISTS(SELECT 1 FROM message_action_extractions a JOIN message_action_extractions b
            ON b.message_id=t.id WHERE a.message_id=s.id)
       AND NOT EXISTS(SELECT 1 FROM message_translations a JOIN message_translations b
            ON b.message_id=t.id WHERE a.message_id=s.id AND b.target_language=a.target_language AND b.include_quotes=a.include_quotes)
       AND NOT EXISTS(SELECT 1 FROM message_summaries a JOIN message_summaries b
            ON b.message_id=t.id WHERE a.message_id=s.id AND b.style=a.style AND b.language=a.language)
     FROM messages s JOIN messages t ON t.id=?2 WHERE s.id=?1";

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
    let transfer_body: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?2)
              AND NOT EXISTS(SELECT 1 FROM message_bodies WHERE message_id=?1)",
        params![id, other],
        |r| r.get(0),
    )?;
    if transfer_body {
        tx.execute(
            "UPDATE messages SET (body_state,body_failure,preview,preview_state,preview_version,has_attachment)=
             (SELECT body_state,body_failure,preview,preview_state,preview_version,has_attachment
              FROM messages WHERE id=?2) WHERE id=?1",
            params![id,other],
        )?;
        tx.execute(
            "UPDATE message_bodies SET message_id=?1 WHERE message_id=?2",
            params![id, other],
        )?;
        tx.execute(
            "UPDATE message_parts SET message_id=?1 WHERE message_id=?2",
            params![id, other],
        )?;
    }
    tx.execute(
        "UPDATE messages SET body_retention='pinned' WHERE id=?1 AND body_retention='cache'
        AND EXISTS(SELECT 1 FROM messages WHERE id=?2 AND body_retention='pinned')",
        params![id, other],
    )?;
    for table in [
        "message_action_states",
        "message_action_extractions",
        "message_summaries",
        "message_translations",
    ] {
        tx.prepare_cached(&format!(
            "UPDATE {table} SET message_id=?1 WHERE message_id=?2"
        ))?
        .execute(params![id, other])?;
    }
    tx.execute(
        "UPDATE drafts SET source_email_id=?1 WHERE source_email_id=?2",
        params![id, other],
    )?;
    let removed = tx.execute(
        "DELETE FROM messages WHERE id=?1 AND coalesce((SELECT position_version FROM message_versions WHERE message_id=?1),0)=?2 AND folder_id=?3 AND uid_validity=?4 AND uid=?5",
        params![other,version,change.to.folder,change.to.generation,change.to.uid],
    )?;
    if removed != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok(())
}
