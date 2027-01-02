//! Conversation threading over cached headers and unreconciled local Sent copies.
//!
//! A conversation is an account-scoped set of messages linked by References /
//! In-Reply-To (optionally requiring normalized base-subject agreement under
//! [`SubjectChangeThreading::Split`]), with a conservative subject fallback for
//! messages that carry no threading headers. Messages that cannot be linked
//! stay without a `conversation_id` and display alone.
use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use uuid::Uuid;

use super::Storage;
use crate::{AppError, settings::SubjectChangeThreading};

/// Subject fallback only joins messages this close in time.
const SUBJECT_WINDOW_DAYS: f64 = 30.0;
/// A subject shared by more messages than this is a mailing pattern, not a thread.
const SUBJECT_GROUP_LIMIT: usize = 20;
/// At most this many referenced IDs (the most recent ones) are looked up.
const REFERENCE_LIMIT: usize = 20;
/// Bumped whenever the threading rules change in a way that needs a rebuild:
/// `conversation_id` is derived data, and rows below the active generation in
/// `threading_state` are re-threaded in the background (see [`Storage::rethread_step_detailed`]).
/// - v2: multi-mode conversation threading, subject-change policy, outbox linkage.
/// - v3: backfill `in_reply_to` / `references_header` / `conversation_id` for
///   pre-v2 unreconciled `outbox` local-sent snapshots.
pub(crate) const THREADING_VERSION: i64 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadingState {
    pub generation: i64,
    pub rule_version: i64,
    pub policy: SubjectChangeThreading,
    pub rebuild_done: bool,
    pub cursor_account_id: String,
    pub cursor_received_at: String,
    pub cursor_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RethreadStepOutcome {
    pub processed: usize,
    pub has_more: bool,
    pub rebuild_finished: bool,
}

struct Row {
    id: String,
    account_id: String,
    message_id: Option<String>,
    subject: String,
    received_at: String,
    in_reply_to: Option<String>,
    references: Option<String>,
    conversation_id: Option<String>,
    threading_version: i64,
}

pub(crate) fn read_threading_state(db: &Connection) -> Result<ThreadingState, AppError> {
    let row = db
        .query_row(
            "SELECT generation, rule_version, policy, rebuild_done,
                    cursor_account_id, cursor_received_at, cursor_id
             FROM threading_state WHERE id = 1",
            [],
            |row| {
                let policy_raw: String = row.get(2)?;
                Ok(ThreadingState {
                    generation: row.get(0)?,
                    rule_version: row.get(1)?,
                    policy: SubjectChangeThreading::from_db_str(&policy_raw),
                    rebuild_done: row.get(3)?,
                    cursor_account_id: row.get(4)?,
                    cursor_received_at: row.get(5)?,
                    cursor_id: row.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or(ThreadingState {
        generation: THREADING_VERSION,
        rule_version: THREADING_VERSION,
        policy: SubjectChangeThreading::Keep,
        rebuild_done: true,
        cursor_account_id: String::new(),
        cursor_received_at: String::new(),
        cursor_id: String::new(),
    }))
}

fn load(db: &Connection, id: &str) -> Result<Option<Row>, AppError> {
    Ok(db
        .query_row(
            "SELECT id, account_id, message_id_header, subject, received_at, in_reply_to,
                    references_header, conversation_id, threading_version
             FROM messages WHERE id = ?1",
            [id],
            |row| {
                Ok(Row {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    message_id: row.get(2)?,
                    subject: row.get(3)?,
                    received_at: row.get(4)?,
                    in_reply_to: row.get(5)?,
                    references: row.get(6)?,
                    conversation_id: row.get(7)?,
                    threading_version: row.get(8)?,
                })
            },
        )
        .optional()?)
}

/// Subject without reply / forward prefixes, trimmed and lower-cased.
pub(crate) fn normalize_subject(subject: &str) -> String {
    strip_prefixes(subject).to_lowercase()
}

fn strip_prefixes(subject: &str) -> &str {
    let mut rest = subject.trim();
    'again: loop {
        for prefix in ["re", "fwd", "fw", "回复", "答复", "转发"] {
            let Some(head) = rest.get(..prefix.len()) else {
                continue;
            };
            if !head.eq_ignore_ascii_case(prefix) {
                continue;
            }
            let tail = rest[prefix.len()..].trim_start();
            if let Some(after) = tail.strip_prefix(':').or_else(|| tail.strip_prefix('：')) {
                rest = after.trim_start();
                continue 'again;
            }
        }
        return rest.trim();
    }
}

pub(crate) fn subjects_compatible(policy: SubjectChangeThreading, left: &str, right: &str) -> bool {
    match policy {
        SubjectChangeThreading::Keep | SubjectChangeThreading::Invalid => true,
        SubjectChangeThreading::Split => normalize_subject(left) == normalize_subject(right),
    }
}

/// Matched rows (oldest first) as `(id, conversation_id, threading_version)`.
type Matched = Vec<(String, Option<String>, i64)>;

/// Picks the canonical conversation id for a set of related rows, merges any
/// distinct active-generation conversation components together, and assigns
/// `member_ids` plus unlinked matched rows to that conversation id.
fn adopt(
    tx: &Connection,
    account_id: &str,
    matched: &Matched,
    extra_active_cids: &[String],
    member_ids: &[&str],
    generation: i64,
) -> Result<String, AppError> {
    let mut active_cids: Vec<String> = Vec::new();
    let mut seen_cids: HashSet<String> = HashSet::new();
    for (_, cid, ver) in matched {
        if *ver >= generation
            && let Some(cid) = cid.as_ref()
            && seen_cids.insert(cid.clone())
        {
            active_cids.push(cid.clone());
        }
    }
    for cid in extra_active_cids {
        if seen_cids.insert(cid.clone()) {
            active_cids.push(cid.clone());
        }
    }
    let cid = active_cids
        .first()
        .cloned()
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    // Union-merge any distinct active-generation sub-threads in this account.
    for stale_cid in active_cids.iter().skip(1) {
        tx.execute(
            "UPDATE messages SET conversation_id = ?1
             WHERE account_id = ?2 AND conversation_id = ?3",
            params![cid, account_id, stale_cid],
        )?;
        tx.execute(
            "UPDATE outbox SET conversation_id = ?1
             WHERE account_id = ?2 AND conversation_id = ?3",
            params![cid, account_id, stale_cid],
        )?;
    }

    for id in member_ids {
        tx.execute(
            "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?3)
             WHERE id = ?2 AND (conversation_id IS NULL OR threading_version < ?3)",
            params![cid, id, generation],
        )?;
    }
    for (id, existing_cid, ver) in matched {
        if existing_cid.is_none() {
            // Pull an unlinked relative (e.g. a solo parent) into the new conversation.
            // If it was still on an older generation, stamp `generation` so an in-progress
            // rebuild will not later reset it back to NULL and split the newly linked pair.
            tx.execute(
                "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?3)
                 WHERE id = ?2 AND conversation_id IS NULL",
                params![cid, id, generation],
            )?;
        } else if *ver < generation {
            // Leave stale-generation rows that still carry an old cid untouched here;
            // the generation sweep will reset and re-link them cleanly in chronological order.
        }
    }
    Ok(cid)
}

pub(crate) const THREAD_REFS_VERSION: i64 = 1;

fn refs_backfill_done_in(tx: &Connection) -> bool {
    tx.prepare_cached("SELECT refs_backfill_done FROM threading_state WHERE id = 1")
        .and_then(|mut s| s.query_row([], |r| r.get::<_, bool>(0)))
        .unwrap_or(false)
}

/// Synchronizes `message_thread_refs` rows for one message inside the caller's
/// transaction using the exact same tokenization as `collect_reference_ids`.
pub(crate) fn sync_message_thread_refs_in_tx(
    tx: &Connection,
    account_id: &str,
    message_id: &str,
    message_id_header: Option<&str>,
    in_reply_to: Option<&str>,
    references_header: Option<&str>,
) -> Result<(), AppError> {
    let own_hdr = message_id_header
        .map(|s| s.trim().trim_matches(['<', '>']))
        .filter(|s| !s.is_empty());
    let refs = collect_reference_ids(own_hdr, in_reply_to, references_header);
    tx.prepare_cached("DELETE FROM message_thread_refs WHERE message_id = ?1")?
        .execute([message_id])?;
    if !refs.is_empty() {
        let mut ins = tx.prepare_cached(
            "INSERT OR IGNORE INTO message_thread_refs (account_id, ref_message_id, message_id)
             VALUES (?1, ?2, ?3)",
        )?;
        for ref_id in refs {
            ins.execute(params![account_id, ref_id, message_id])?;
        }
    }
    Ok(())
}

/// Refreshes `message_thread_refs` for `message_id` by reading its stored headers.
pub(crate) fn sync_message_thread_refs_by_id_in_tx(
    tx: &Connection,
    message_id: &str,
) -> Result<(), AppError> {
    type HeaderRefRow = (String, Option<String>, Option<String>, Option<String>);
    let row: Option<HeaderRefRow> = tx
        .prepare_cached(
            "SELECT account_id, message_id_header, in_reply_to, references_header
             FROM messages WHERE id = ?1",
        )?
        .query_row([message_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    if let Some((account_id, msg_hdr, in_reply_to, references)) = row {
        sync_message_thread_refs_in_tx(
            tx,
            &account_id,
            message_id,
            msg_hdr.as_deref(),
            in_reply_to.as_deref(),
            references.as_deref(),
        )?;
    }
    Ok(())
}

fn collect_reference_ids(
    message_id: Option<&str>,
    in_reply_to: Option<&str>,
    references: Option<&str>,
) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for id in references
        .iter()
        .flat_map(|list| list.split_whitespace())
        .chain(in_reply_to)
    {
        let id = id.trim_matches(['<', '>']);
        if !id.is_empty() && message_id != Some(id) && seen.insert(id.to_owned()) {
            wanted.push(id.to_owned());
        }
    }
    if wanted.len() > REFERENCE_LIMIT {
        wanted.drain(..wanted.len() - REFERENCE_LIMIT);
    }
    wanted
}

fn by_references(
    tx: &Connection,
    message: &Row,
    policy: SubjectChangeThreading,
    generation: i64,
) -> Result<Option<String>, AppError> {
    let wanted = collect_reference_ids(
        message.message_id.as_deref(),
        message.in_reply_to.as_deref(),
        message.references.as_deref(),
    );
    if wanted.is_empty() {
        return Ok(None);
    }
    // Rows are related when they are one of the referenced messages or when
    // they reference one of them too (siblings of an uncached root). Split
    // into a 2-arm UNION so arm 1 (`message_id_header IN (...)`) hits
    // `messages_by_message_id` while arm 2 covers `in_reply_to` and
    // `references_header` in a single account scan (skipping NULL/empty
    // references with a cheap substring pre-check before concatenating spaces).
    let marks = vec!["?"; wanted.len()].join(",");
    let raw_matched: Vec<(String, Option<String>, i64, String)> = if refs_backfill_done_in(tx) {
        let sql = format!(
            "SELECT id, conversation_id, threading_version, subject FROM (
                 SELECT id, conversation_id, threading_version, subject, received_at
                 FROM messages INDEXED BY messages_by_message_id
                 WHERE account_id = ? AND id <> ? AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND message_id_header IN ({marks})
                 UNION
                 SELECT m.id, m.conversation_id, m.threading_version, m.subject, m.received_at
                 FROM message_thread_refs r
                 JOIN messages m ON m.id = r.message_id
                 WHERE r.account_id = ? AND r.ref_message_id IN ({marks})
                   AND m.account_id = ? AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.id <> ?
             )
             ORDER BY received_at ASC, id ASC"
        );
        let mut values: Vec<Value> = Vec::with_capacity(4 + wanted.len() * 2);
        values.push(message.account_id.clone().into());
        values.push(message.id.clone().into());
        values.extend(wanted.iter().cloned().map(Value::from));
        values.push(message.account_id.clone().into());
        values.extend(wanted.iter().cloned().map(Value::from));
        values.push(message.account_id.clone().into());
        values.push(message.id.clone().into());
        tx.prepare(&sql)?
            .query_map(params_from_iter(values), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?
    } else {
        let tokens = vec![
            "(instr(references_header, ?) > 0 AND instr(' ' || references_header || ' ', ' ' || ? || ' ') > 0)";
            wanted.len()
        ]
        .join(" OR ");
        let sql = format!(
            "SELECT id, conversation_id, threading_version, subject FROM (
                 SELECT id, conversation_id, threading_version, subject, received_at FROM messages
                  WHERE account_id = ? AND id <> ? AND message_id_header IN ({marks})
                 UNION
                 SELECT id, conversation_id, threading_version, subject, received_at FROM messages
                  WHERE account_id = ? AND id <> ?
                    AND (in_reply_to IN ({marks})
                         OR (references_header IS NOT NULL AND references_header <> '' AND ({tokens})))
             )
             ORDER BY received_at ASC, id ASC"
        );
        let mut values: Vec<Value> = Vec::with_capacity(4 + wanted.len() * 4);
        values.push(message.account_id.clone().into());
        values.push(message.id.clone().into());
        values.extend(wanted.iter().cloned().map(Value::from));
        values.push(message.account_id.clone().into());
        values.push(message.id.clone().into());
        values.extend(wanted.iter().cloned().map(Value::from));
        for id in &wanted {
            values.push(Value::from(id.clone()));
            values.push(Value::from(id.clone()));
        }
        tx.prepare(&sql)?
            .query_map(params_from_iter(values), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?
    };
    let matched: Matched = raw_matched
        .into_iter()
        .filter(|(_, _, _, other_subject)| {
            subjects_compatible(policy, &message.subject, other_subject)
        })
        .map(|(id, cid, ver, _)| (id, cid, ver))
        .collect();

    // Also link against any unreconciled accepted local Sent copies referenced by this reply.
    let outbox_marks = vec!["?"; wanted.len() * 2].join(",");
    let outbox_sql = format!(
        "SELECT id, conversation_id, subject FROM outbox
         WHERE account_id = ?
           AND state = 'accepted' AND server_copy_message_id IS NULL
           AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
           AND snapshot_hash IS NOT NULL
           AND message_id IN ({outbox_marks})
         ORDER BY accepted_at ASC, id ASC"
    );
    let mut outbox_values: Vec<Value> = Vec::with_capacity(1 + wanted.len() * 2);
    outbox_values.push(message.account_id.clone().into());
    for id in &wanted {
        outbox_values.push(Value::from(id.clone()));
        outbox_values.push(Value::from(format!("<{id}>")));
    }
    let matched_outbox: Vec<(String, Option<String>)> = tx
        .prepare(&outbox_sql)?
        .query_map(params_from_iter(outbox_values), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(_, _, other_subject)| {
            subjects_compatible(policy, &message.subject, other_subject)
        })
        .map(|(id, cid, _)| (id, cid))
        .collect();
    let extra_cids: Vec<String> = matched_outbox
        .iter()
        .filter_map(|(_, cid)| cid.clone())
        .collect();

    // Even with no cached relative, the message opens a conversation that
    // later arrivals can join.
    let cid = adopt(
        tx,
        &message.account_id,
        &matched,
        &extra_cids,
        &[&message.id],
        generation,
    )?;
    for (outbox_id, existing) in matched_outbox {
        if existing.is_none() {
            tx.execute(
                "UPDATE outbox SET conversation_id = ?1 WHERE id = ?2 AND conversation_id IS NULL",
                params![cid, outbox_id],
            )?;
        }
    }
    Ok(Some(cid))
}

/// A message that arrived after its replies (including unreconciled local Sent
/// copies): they already name it.
fn by_children(
    tx: &Connection,
    message: &Row,
    policy: SubjectChangeThreading,
    generation: i64,
) -> Result<Option<String>, AppError> {
    let Some(message_id) = message.message_id.as_deref() else {
        return Ok(None);
    };
    let raw_matched: Vec<(String, Option<String>, i64, String)> = if refs_backfill_done_in(tx) {
        tx.prepare_cached(
            "SELECT m.id, m.conversation_id, m.threading_version, m.subject
             FROM message_thread_refs r
             JOIN messages m ON m.id = r.message_id
             WHERE r.account_id = ?1 AND r.ref_message_id = ?3
               AND m.account_id = ?1 AND m.remote_state = 'present' AND m.id NOT IN (SELECT message_id FROM message_move_resolutions) AND m.id <> ?2
             ORDER BY m.received_at ASC, m.id ASC",
        )?
        .query_map(params![message.account_id, message.id, message_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?
    } else {
        tx.prepare_cached(
            "SELECT id, conversation_id, threading_version, subject FROM messages
             WHERE account_id = ?1 AND id <> ?2
               AND (in_reply_to = ?3
                    OR (references_header IS NOT NULL AND references_header <> ''
                        AND instr(references_header, ?3) > 0
                        AND instr(' ' || references_header || ' ', ' ' || ?3 || ' ') > 0))
             ORDER BY received_at ASC, id ASC",
        )?
        .query_map(params![message.account_id, message.id, message_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<_, _>>()?
    };
    let matched: Matched = raw_matched
        .into_iter()
        .filter(|(_, _, _, other_subject)| {
            subjects_compatible(policy, &message.subject, other_subject)
        })
        .map(|(id, cid, ver, _)| (id, cid, ver))
        .collect();

    let outbox_children: Vec<(String, Option<String>)> = tx
        .prepare(
            "SELECT id, conversation_id, subject FROM outbox
             WHERE account_id = ?1
               AND state = 'accepted' AND server_copy_message_id IS NULL
               AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
               AND snapshot_hash IS NOT NULL
               AND (in_reply_to = ?2
                    OR (references_header IS NOT NULL AND references_header <> ''
                        AND instr(references_header, ?2) > 0
                        AND instr(' ' || references_header || ' ', ' ' || ?2 || ' ') > 0))
             ORDER BY accepted_at ASC, id ASC",
        )?
        .query_map(params![message.account_id, message_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(_, _, other_subject)| {
            subjects_compatible(policy, &message.subject, other_subject)
        })
        .map(|(id, cid, _)| (id, cid))
        .collect();

    if matched.is_empty() && outbox_children.is_empty() {
        return Ok(None);
    }
    let extra_cids: Vec<String> = outbox_children
        .iter()
        .filter_map(|(_, cid)| cid.clone())
        .collect();
    let cid = adopt(
        tx,
        &message.account_id,
        &matched,
        &extra_cids,
        &[&message.id],
        generation,
    )?;
    for (outbox_id, existing) in outbox_children {
        if existing.as_deref() != Some(cid.as_str()) {
            tx.execute(
                "UPDATE outbox SET conversation_id = ?1 WHERE id = ?2",
                params![cid, outbox_id],
            )?;
        }
    }
    Ok(Some(cid))
}

/// Subject matching is only for messages without threading headers, so it
/// never merges into a header-built thread.
fn by_subject_fallback(
    tx: &Connection,
    message: &Row,
    generation: i64,
) -> Result<Option<String>, AppError> {
    if message.in_reply_to.is_some() || message.references.is_some() {
        return Ok(None);
    }
    by_subject(tx, message, generation)
}

/// Lower-cased addresses of a JSON `[{name, address}]` column.
fn addresses(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry.get("address")?.as_str().map(str::to_ascii_lowercase))
        .collect()
}

/// Who the message was exchanged with: the recipients of a message the
/// account sent, otherwise its sender.
fn counterpart(me: &str, from: &str, to: &str, cc: &str) -> (bool, HashSet<String>) {
    let from = from.to_ascii_lowercase();
    if from == me {
        (
            true,
            addresses(to).into_iter().chain(addresses(cc)).collect(),
        )
    } else {
        (false, HashSet::from([from]))
    }
}

/// Subject fallback joins only a real two-way exchange with one counterpart:
/// one-way notifications sharing a subject are not a conversation.
fn by_subject(tx: &Connection, message: &Row, generation: i64) -> Result<Option<String>, AppError> {
    let subject = normalize_subject(&message.subject);
    if subject.is_empty() {
        return Ok(None);
    }
    let me: String = tx.query_row(
        "SELECT lower(email_address) FROM accounts WHERE id = ?1",
        [&message.account_id],
        |row| row.get(0),
    )?;
    let (own_sent, own_peers) = tx.query_row(
        "SELECT from_address, to_addresses, cc_addresses FROM messages WHERE id = ?1",
        [&message.id],
        |row| {
            Ok(counterpart(
                &me,
                &row.get::<_, String>(0)?,
                &row.get::<_, String>(1)?,
                &row.get::<_, String>(2)?,
            ))
        },
    )?;
    // SQLite folds only ASCII case, so the pre-filter works on the stripped
    // subject with the same folding; the exact comparison happens below.
    let prefilter = strip_prefixes(&message.subject).to_ascii_lowercase();
    let date_window = chrono::DateTime::parse_from_rfc3339(&message.received_at)
        .ok()
        .map(|dt| {
            let utc = dt.with_timezone(&chrono::Utc);
            let window = chrono::Duration::days(SUBJECT_WINDOW_DAYS as i64);
            let lo = (utc - window).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let hi = (utc + window).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            (lo, hi)
        });
    type SubjectCandidateRow = (String, Option<String>, i64, String, String, String, String);
    let candidates: Vec<SubjectCandidateRow> = if let Some((lo, hi)) = date_window {
        let mut statement = tx.prepare_cached(
                "SELECT id, conversation_id, threading_version, subject, from_address, to_addresses, cc_addresses
                 FROM messages INDEXED BY messages_by_account
                 WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
                   AND received_at >= ?3 AND received_at <= ?4
                   AND id <> ?2 AND in_reply_to IS NULL AND references_header IS NULL
                   AND instr(lower(subject), ?5) > 0
                 ORDER BY received_at ASC, id ASC",
            )?;
        statement
            .query_map(
                params![message.account_id, message.id, lo, hi, prefilter],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?
    } else {
        let mut statement = tx.prepare_cached(
                "SELECT id, conversation_id, threading_version, subject, from_address, to_addresses, cc_addresses
                 FROM messages
                 WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND id <> ?2 AND in_reply_to IS NULL AND references_header IS NULL
                   AND abs(julianday(received_at) - julianday(?3)) <= ?4
                   AND instr(lower(subject), ?5) > 0
                 ORDER BY received_at ASC, id ASC",
            )?;
        statement
            .query_map(
                params![
                    message.account_id,
                    message.id,
                    message.received_at,
                    SUBJECT_WINDOW_DAYS,
                    prefilter
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?
    };
    let (mut matched, mut any_sent, mut any_received) = (Matched::new(), own_sent, !own_sent);
    for (id, cid, ver, other, from, to, cc) in candidates {
        if normalize_subject(&other) != subject {
            continue;
        }
        let (sent, peers) = counterpart(&me, &from, &to, &cc);
        if peers.is_disjoint(&own_peers) {
            continue;
        }
        any_sent |= sent;
        any_received |= !sent;
        matched.push((id, cid, ver));
    }
    if matched.is_empty() || matched.len() + 1 > SUBJECT_GROUP_LIMIT || !(any_sent && any_received)
    {
        return Ok(None);
    }
    Ok(Some(adopt(
        tx,
        &message.account_id,
        &matched,
        &[],
        &[&message.id],
        generation,
    )?))
}

/// Best-effort extraction of `In-Reply-To` and `References` from an unreconciled
/// outbox row's frozen MIME snapshot on disk (used to backfill historical rows
/// created before `outbox.in_reply_to` / `references_header` existed).
fn extract_outbox_thread_headers(
    blobs: &super::bodies::BlobStore,
    sha256: &str,
    size: u64,
) -> (Option<String>, Option<String>) {
    const HEADER_PREFIX_LIMIT: usize = 65_536;
    let Some(prefix) = blobs.read_header_prefix(
        &super::bodies::StoredBlob {
            sha256: sha256.to_owned(),
            size,
        },
        HEADER_PREFIX_LIMIT,
    ) else {
        return (None, None);
    };
    let header_slice = prefix
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| &prefix[..p + 4])
        .or_else(|| {
            prefix
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|p| &prefix[..p + 2])
        })
        .unwrap_or(&prefix);
    let Some(parsed) = mail_parser::MessageParser::default().parse_headers(header_slice) else {
        return (None, None);
    };
    let in_reply_to = crate::sync::headers::thread_ids(parsed.in_reply_to())
        .into_iter()
        .next();
    let references = {
        let joined = crate::sync::headers::thread_ids(parsed.references()).join(" ");
        (!joined.is_empty()).then_some(joined)
    };
    (in_reply_to, references)
}

/// Re-links live/accepted outbox rows of `account_id` against the rebuilt
/// `messages` rows (and earlier outbox rows) under `(policy, generation)`.
fn rethread_outbox_for_account(
    tx: &Connection,
    blobs: &super::bodies::BlobStore,
    account_id: &str,
    policy: SubjectChangeThreading,
    generation: i64,
) -> Result<(), AppError> {
    struct OutboxRethreadRow {
        id: String,
        message_id: Option<String>,
        subject: String,
        conversation_id: Option<String>,
        in_reply_to: Option<String>,
        references_header: Option<String>,
        snapshot_hash: Option<String>,
        snapshot_size: Option<i64>,
        snapshot_released_at: Option<String>,
    }
    let rows: Vec<OutboxRethreadRow> = tx
        .prepare(
            "SELECT id, message_id, subject, conversation_id, in_reply_to, references_header,
                    snapshot_hash, snapshot_size, snapshot_released_at
             FROM outbox
             WHERE account_id = ?1
               AND state IN ('queued', 'sending', 'accepted', 'unknown')
               AND server_copy_message_id IS NULL
               AND deleted_locally_at IS NULL
             ORDER BY COALESCE(accepted_at, created_at) ASC, id ASC",
        )?
        .query_map([account_id], |row| {
            Ok(OutboxRethreadRow {
                id: row.get(0)?,
                message_id: row.get(1)?,
                subject: row.get(2)?,
                conversation_id: row.get(3)?,
                in_reply_to: row.get(4)?,
                references_header: row.get(5)?,
                snapshot_hash: row.get(6)?,
                snapshot_size: row.get(7)?,
                snapshot_released_at: row.get(8)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    for mut row in rows {
        if row.in_reply_to.is_none()
            && row.references_header.is_none()
            && row.snapshot_released_at.is_none()
            && let (Some(sha256), Some(size)) = (
                row.snapshot_hash.as_deref(),
                row.snapshot_size.and_then(|s| u64::try_from(s).ok()),
            )
        {
            let (parsed_reply, parsed_refs) = extract_outbox_thread_headers(blobs, sha256, size);
            if parsed_reply.is_some() || parsed_refs.is_some() {
                tx.execute(
                    "UPDATE outbox
                     SET in_reply_to = ?1, references_header = ?2
                     WHERE id = ?3 AND in_reply_to IS NULL AND references_header IS NULL",
                    params![parsed_reply, parsed_refs, row.id],
                )?;
                row.in_reply_to = parsed_reply;
                row.references_header = parsed_refs;
            }
        }
        let mut new_cid = resolve_outbox_conversation_id(
            tx,
            account_id,
            None,
            &row.subject,
            row.in_reply_to.as_deref(),
            row.references_header.as_deref(),
            Some(&row.id),
            policy,
            generation,
        )?;
        // When an outbox row cannot link upward (e.g. a new message, detached reply,
        // or subject-split reply under `Split`), preserve or establish its link to
        // compatible active-generation child replies that already arrived in `messages`.
        if new_cid.is_none()
            && let Some(mid) = row
                .message_id
                .as_deref()
                .map(|value| value.trim().trim_matches(['<', '>']).trim())
                .filter(|value| !value.is_empty())
        {
            let child_rows: Vec<(String, String, Option<String>)> = tx
                .prepare(
                    "SELECT id, subject, conversation_id FROM messages
                     WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND threading_version >= ?2
                       AND (in_reply_to = ?3 OR instr(' ' || COALESCE(references_header, '') || ' ', ' ' || ?3 || ' ') > 0)
                     ORDER BY received_at ASC, id ASC",
                )?
                .query_map(params![account_id, generation, mid], |child| {
                    Ok((child.get(0)?, child.get(1)?, child.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            let compatible_children: Vec<_> = child_rows
                .into_iter()
                .filter(|(_, child_subject, _)| {
                    subjects_compatible(policy, &row.subject, child_subject)
                })
                .collect();
            if !compatible_children.is_empty() {
                let cid = compatible_children
                    .iter()
                    .find_map(|(_, _, existing)| existing.clone())
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                for (child_id, _, existing) in &compatible_children {
                    if existing.is_none() {
                        tx.execute(
                            "UPDATE messages SET conversation_id = ?1 WHERE id = ?2 AND conversation_id IS NULL",
                            params![cid, child_id],
                        )?;
                    }
                }
                new_cid = Some(cid);
            }
        }
        if new_cid != row.conversation_id {
            tx.execute(
                "UPDATE outbox SET conversation_id = ?1 WHERE id = ?2",
                params![new_cid, row.id],
            )?;
        }
    }
    Ok(())
}

/// Resolves (or creates on a solo parent) the `conversation_id` for a linked
/// outbox reply under the active `(policy, generation)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_outbox_conversation_id(
    tx: &Connection,
    account_id: &str,
    source_email_id: Option<&str>,
    subject: &str,
    in_reply_to: Option<&str>,
    references_header: Option<&str>,
    exclude_outbox_id: Option<&str>,
    policy: SubjectChangeThreading,
    generation: i64,
) -> Result<Option<String>, AppError> {
    let wanted = collect_reference_ids(None, in_reply_to, references_header);
    if source_email_id.is_none() && wanted.is_empty() {
        return Ok(None);
    }

    // 1. Direct lookup by `source_email_id` in `messages`.
    if let Some(source_id) = source_email_id.filter(|id| !id.is_empty())
        && let Some((id, mid, parent_subject, cid)) = tx
            .query_row(
                "SELECT id, message_id_header, subject, conversation_id
                 FROM messages WHERE id = ?1 AND account_id = ?2 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)",
                params![source_id, account_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
        && subjects_compatible(policy, subject, &parent_subject)
    {
        let cid = match cid {
            // Reuse any existing conversation_id (active or stale-generation) without
            // bumping `threading_version`, so an in-progress rebuild still visits stale rows
            // and re-links this outbox entry afterwards via `rethread_outbox_for_account`.
            Some(existing) => existing,
            None => {
                let fresh = Uuid::new_v4().to_string();
                tx.execute(
                    "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?3)
                     WHERE id = ?2 AND conversation_id IS NULL",
                    params![fresh, id, generation],
                )?;
                if let Some(mid) = mid.as_deref().filter(|value| !value.is_empty()) {
                    tx.execute(
                        "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?4)
                         WHERE account_id = ?2 AND message_id_header = ?3 AND conversation_id IS NULL",
                        params![fresh, account_id, mid, generation],
                    )?;
                }
                fresh
            }
        };
        return Ok(Some(cid));
    }

    if wanted.is_empty() {
        return Ok(None);
    }

    // 2. Lookup by `References` / `In-Reply-To` in `messages`.
    struct ParentCandidate {
        id: String,
        subject: String,
        cid: Option<String>,
        ver: i64,
    }
    let marks = vec!["?"; wanted.len()].join(",");
    let sql = format!(
        "SELECT id, subject, conversation_id, threading_version FROM messages
         WHERE account_id = ? AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND message_id_header IN ({marks})
         ORDER BY received_at ASC, id ASC"
    );
    let mut values: Vec<Value> = vec![account_id.to_owned().into()];
    values.extend(wanted.iter().cloned().map(Value::from));
    let candidates: Vec<ParentCandidate> = tx
        .prepare(&sql)?
        .query_map(params_from_iter(values), |row| {
            Ok(ParentCandidate {
                id: row.get(0)?,
                subject: row.get(1)?,
                cid: row.get(2)?,
                ver: row.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let compatible: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| subjects_compatible(policy, subject, &candidate.subject))
        .collect();
    if !compatible.is_empty() {
        let cid = compatible
            .iter()
            .find_map(|c| (c.ver >= generation).then(|| c.cid.clone()).flatten())
            .or_else(|| compatible.iter().find_map(|c| c.cid.clone()))
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        for candidate in &compatible {
            if candidate.cid.is_none() {
                tx.execute(
                    "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?3)
                     WHERE id = ?2 AND conversation_id IS NULL",
                    params![cid, candidate.id, generation],
                )?;
            }
        }
        return Ok(Some(cid));
    }

    // 3. Fallback: parent is itself an unreconciled local Sent copy in `outbox`.
    let outbox_sql = format!(
        "SELECT id, subject, conversation_id FROM outbox
         WHERE account_id = ? AND (? IS NULL OR id <> ?)
           AND state IN ('queued', 'sending', 'accepted', 'unknown')
           AND server_copy_message_id IS NULL AND deleted_locally_at IS NULL
           AND trim(COALESCE(message_id, ''), '<>') IN ({marks})
         ORDER BY COALESCE(accepted_at, created_at) ASC, id ASC"
    );
    let mut outbox_values: Vec<Value> = vec![
        account_id.to_owned().into(),
        exclude_outbox_id.map_or(Value::Null, |id| Value::from(id.to_owned())),
        exclude_outbox_id.map_or(Value::Null, |id| Value::from(id.to_owned())),
    ];
    outbox_values.extend(wanted.iter().cloned().map(Value::from));
    let outbox_parents: Vec<(String, String, Option<String>)> = tx
        .prepare(&outbox_sql)?
        .query_map(params_from_iter(outbox_values), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let compatible_outbox: Vec<_> = outbox_parents
        .into_iter()
        .filter(|(_, parent_subject, _)| subjects_compatible(policy, subject, parent_subject))
        .collect();
    if let Some((parent_outbox_id, _, existing_cid)) = compatible_outbox.first() {
        let cid = existing_cid
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if existing_cid.is_none() {
            tx.execute(
                "UPDATE outbox SET conversation_id = ?1 WHERE id = ?2 AND conversation_id IS NULL",
                params![cid, parent_outbox_id],
            )?;
        }
        return Ok(Some(cid));
    }

    Ok(None)
}

/// Assigns `conversation_id` to the given messages inside one transaction.
/// When `reset_existing` is true (a policy/generation rebuild), existing
/// `conversation_id` values on the target rows are cleared before re-deriving.
fn assign_conversations_in_tx(
    tx: &rusqlite::Transaction<'_>,
    message_ids: &[String],
    policy: SubjectChangeThreading,
    generation: i64,
    reset_existing: bool,
) -> Result<(), AppError> {
    if message_ids.is_empty() {
        return Ok(());
    }
    if reset_existing {
        for id in message_ids {
            tx.execute(
                "UPDATE messages SET conversation_id = NULL WHERE id = ?1 AND threading_version < ?2",
                params![id, generation],
            )?;
        }
    }
    let mut messages = Vec::new();
    for id in message_ids {
        if let Some(row) = load(tx, id)? {
            if reset_existing && row.threading_version >= generation {
                continue;
            }
            messages.push(row);
        }
    }
    // Oldest first, so a reply in the same batch finds its parent already linked.
    messages.sort_by(|a, b| a.received_at.cmp(&b.received_at).then(a.id.cmp(&b.id)));
    let mut assigned: Vec<(Row, String)> = Vec::new();
    for message in messages {
        // Already linked at the active generation (stored earlier, or pulled in
        // by an earlier message of this batch): nothing to derive.
        let fresh = load(tx, &message.id)?;
        let current = fresh.and_then(|row| {
            (row.threading_version >= generation || !reset_existing)
                .then_some(row.conversation_id)
                .flatten()
        });
        let cid = match current {
            Some(cid) => Some(cid),
            None => match by_references(tx, &message, policy, generation)? {
                Some(cid) => Some(cid),
                None => match by_children(tx, &message, policy, generation)? {
                    Some(cid) => Some(cid),
                    None => by_subject_fallback(tx, &message, generation)?,
                },
            },
        };
        if let Some(cid) = cid {
            assigned.push((message, cid));
        }
    }
    // Every processed row records the generation it was threaded with, linked or not.
    for id in message_ids {
        tx.execute(
            "UPDATE messages SET threading_version = MAX(threading_version, ?1) WHERE id = ?2",
            params![generation, id],
        )?;
    }
    // Older cached messages (and unreconciled outbox replies) that arrived before
    // their parent, including out-of-order middle replies that bridge two active-gen threads.
    for (message, initial_cid) in &assigned {
        let cid = load(tx, &message.id)?
            .and_then(|row| row.conversation_id)
            .unwrap_or_else(|| initial_cid.clone());
        if let Some(message_id) = message.message_id.as_deref() {
            let child_candidates: Vec<(String, Option<String>, i64, String)> = tx
                .prepare(
                    "SELECT id, conversation_id, threading_version, subject FROM messages
                     WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) AND id <> ?2
                       AND (in_reply_to = ?3
                            OR (references_header IS NOT NULL AND references_header <> ''
                                AND instr(references_header, ?3) > 0
                                AND instr(' ' || references_header || ' ', ' ' || ?3 || ' ') > 0))
                     ORDER BY received_at ASC, id ASC",
                )?
                .query_map(params![message.account_id, message.id, message_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?;
            for (child_id, child_cid, child_ver, child_subject) in child_candidates {
                if !subjects_compatible(policy, &message.subject, &child_subject) {
                    continue;
                }
                match child_cid {
                    None => {
                        tx.execute(
                            "UPDATE messages SET conversation_id = ?1, threading_version = MAX(threading_version, ?3)
                             WHERE id = ?2 AND conversation_id IS NULL",
                            params![cid, child_id, generation],
                        )?;
                    }
                    Some(stale_cid) if child_ver >= generation && stale_cid != cid => {
                        tx.execute(
                            "UPDATE messages SET conversation_id = ?1
                             WHERE account_id = ?2 AND conversation_id = ?3",
                            params![cid, message.account_id, stale_cid],
                        )?;
                        tx.execute(
                            "UPDATE outbox SET conversation_id = ?1
                             WHERE account_id = ?2 AND conversation_id = ?3",
                            params![cid, message.account_id, stale_cid],
                        )?;
                    }
                    Some(_) => {}
                }
            }

            let outbox_children: Vec<(String, Option<String>, String)> = tx
                .prepare(
                    "SELECT id, conversation_id, subject FROM outbox
                     WHERE account_id = ?1
                       AND state = 'accepted' AND server_copy_message_id IS NULL
                       AND deleted_locally_at IS NULL AND snapshot_released_at IS NULL
                       AND snapshot_hash IS NOT NULL
                       AND (in_reply_to = ?2
                            OR (references_header IS NOT NULL AND references_header <> ''
                                AND instr(references_header, ?2) > 0
                                AND instr(' ' || references_header || ' ', ' ' || ?2 || ' ') > 0))
                     ORDER BY accepted_at ASC, id ASC",
                )?
                .query_map(params![message.account_id, message_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            for (outbox_id, outbox_cid, outbox_subject) in outbox_children {
                if !subjects_compatible(policy, &message.subject, &outbox_subject) {
                    continue;
                }
                match outbox_cid {
                    None => {
                        tx.execute(
                            "UPDATE outbox SET conversation_id = ?1 WHERE id = ?2 AND conversation_id IS NULL",
                            params![cid, outbox_id],
                        )?;
                    }
                    Some(stale_cid) if stale_cid != cid => {
                        tx.execute(
                            "UPDATE messages SET conversation_id = ?1
                             WHERE account_id = ?2 AND conversation_id = ?3 AND threading_version >= ?4",
                            params![cid, message.account_id, stale_cid, generation],
                        )?;
                        tx.execute(
                            "UPDATE outbox SET conversation_id = ?1
                             WHERE account_id = ?2 AND conversation_id = ?3",
                            params![cid, message.account_id, stale_cid],
                        )?;
                    }
                    Some(_) => {}
                }
            }
        }
        if !reset_existing {
            // A newer reply arriving in the inbox automatically wakes active snoozes on this thread.
            super::snoozes::clear_active_for_conversation(
                tx,
                &message.account_id,
                &cid,
                &message.id,
                &message.received_at,
            )?;
            // A newer non-self reply automatically resolves active or overdue Watch-for-Reply tracking.
            super::reply_watches::resolve_on_incoming_reply(
                tx,
                &message.account_id,
                &cid,
                &message.id,
                &message.received_at,
            )?;
        }
    }
    Ok(())
}

/// Assigns `conversation_id` to the given just-stored messages. Never fails
/// the caller's sync: the caller decides what to do with an error.
pub(crate) fn assign_conversations(
    storage: &mut Storage,
    new_message_ids: &[String],
) -> Result<(), AppError> {
    if new_message_ids.is_empty() {
        return Ok(());
    }
    let state = read_threading_state(&storage.db)?;
    let tx = storage.db.transaction()?;
    assign_conversations_in_tx(&tx, new_message_ids, state.policy, state.generation, false)?;
    tx.commit()?;
    Ok(())
}

impl Storage {
    /// Reconciles the database threading policy with settings. Returns `true`
    /// when background re-threading work is pending (either newly scheduled or
    /// still unfinished).
    pub(crate) fn set_subject_change_threading(
        &mut self,
        policy: SubjectChangeThreading,
    ) -> Result<bool, AppError> {
        let policy = match policy {
            SubjectChangeThreading::Split => SubjectChangeThreading::Split,
            SubjectChangeThreading::Keep | SubjectChangeThreading::Invalid => {
                SubjectChangeThreading::Keep
            }
        };
        let state = read_threading_state(&self.db)?;
        if state.policy != policy || state.rule_version != THREADING_VERSION {
            let next_generation = (state.generation + 1).max(THREADING_VERSION);
            self.db.execute(
                "UPDATE threading_state
                 SET generation = ?1, rule_version = ?2, policy = ?3,
                     rebuild_done = 0, cursor_account_id = '', cursor_received_at = '', cursor_id = ''
                 WHERE id = 1",
                params![next_generation, THREADING_VERSION, policy.as_db_str()],
            )?;
            return Ok(true);
        }
        Ok(!state.rebuild_done)
    }

    /// Threads up to `limit` pending or stale-generation messages, oldest first,
    /// returning detailed progress for the background worker.
    #[cfg(test)]
    pub(crate) fn rethread_step_detailed(
        &mut self,
        limit: usize,
    ) -> Result<RethreadStepOutcome, AppError> {
        self.rethread_step_with_budget(limit, None)
    }

    /// Populates one bounded batch of `message_thread_refs` rows walking
    /// `messages.id > cursor ORDER BY id ASC LIMIT batch` (PK range scan).
    /// Returns `true` when the backfill is complete.
    pub(crate) fn thread_refs_backfill_step(
        &mut self,
        batch: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<bool, AppError> {
        let (version, done, cursor): (i64, bool, String) = self
            .db
            .prepare_cached(
                "SELECT refs_version, refs_backfill_done, refs_cursor_id FROM threading_state WHERE id = 1",
            )?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if done && version == THREAD_REFS_VERSION {
            return Ok(true);
        }
        let started = std::time::Instant::now();
        let tx = self.db.transaction()?;
        let effective_cursor = if version != THREAD_REFS_VERSION {
            tx.execute("DELETE FROM message_thread_refs", [])?;
            tx.execute(
                "UPDATE threading_state SET refs_version = ?1, refs_backfill_done = 0, refs_cursor_id = '' WHERE id = 1",
                [THREAD_REFS_VERSION],
            )?;
            String::new()
        } else {
            cursor
        };
        type BackfillRefRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<BackfillRefRow> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id, account_id, message_id_header, in_reply_to, references_header
                 FROM messages
                 WHERE id > ?1
                 ORDER BY id ASC
                 LIMIT ?2",
            )?;
            stmt.query_map(params![effective_cursor, batch as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if rows.is_empty() {
            tx.execute(
                "UPDATE threading_state SET refs_backfill_done = 1 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            return Ok(true);
        }
        let mut last_id = rows[0].0.as_str();
        let mut completed_batch = true;
        for (idx, (id, account_id, msg_hdr, in_reply_to, references)) in rows.iter().enumerate() {
            if in_reply_to.is_some() || references.is_some() {
                sync_message_thread_refs_in_tx(
                    &tx,
                    account_id,
                    id,
                    msg_hdr.as_deref(),
                    in_reply_to.as_deref(),
                    references.as_deref(),
                )?;
            }
            last_id = id.as_str();
            if idx + 1 < rows.len()
                && let Some(limit) = budget
                && started.elapsed() >= limit
            {
                completed_batch = false;
                break;
            }
        }
        let finished = completed_batch && rows.len() < batch;
        tx.execute(
            "UPDATE threading_state SET refs_cursor_id = ?1, refs_backfill_done = ?2 WHERE id = 1",
            params![last_id, i32::from(finished)],
        )?;
        tx.commit()?;
        Ok(finished)
    }

    /// Like [`Self::rethread_step_detailed`], optionally stopping early once
    /// `budget` has elapsed after completing at least one message so
    /// foreground writes never wait seconds on the primary writer mutex.
    pub(crate) fn rethread_step_with_budget(
        &mut self,
        limit: usize,
        budget: Option<std::time::Duration>,
    ) -> Result<RethreadStepOutcome, AppError> {
        const RETHREAD_SUB_BATCH: usize = 8;
        let started = std::time::Instant::now();
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let state = read_threading_state(&self.db)?;

        // 1. Fast path: drain newly inserted or revived rows with `threading_version < 1`,
        //    which directly uses the partial `messages_pending_rethread` index.
        let pending_ids: Vec<String> = self
            .db
            .prepare(
                "SELECT id FROM messages WHERE threading_version < 1
                 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions) ORDER BY received_at ASC, id ASC LIMIT ?1",
            )?
            .query_map([limit_i64], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if !pending_ids.is_empty() {
            let tx = self.db.transaction()?;
            let mut processed = 0usize;
            if let Some(max_elapsed) = budget {
                for chunk in pending_ids.chunks(RETHREAD_SUB_BATCH) {
                    assign_conversations_in_tx(&tx, chunk, state.policy, state.generation, false)?;
                    processed += chunk.len();
                    if processed < pending_ids.len() && started.elapsed() >= max_elapsed {
                        break;
                    }
                }
            } else {
                assign_conversations_in_tx(
                    &tx,
                    &pending_ids,
                    state.policy,
                    state.generation,
                    false,
                )?;
                processed = pending_ids.len();
            }
            tx.commit()?;
            return Ok(RethreadStepOutcome {
                processed,
                has_more: processed < pending_ids.len()
                    || pending_ids.len() >= limit
                    || !state.rebuild_done,
                rebuild_finished: false,
            });
        }

        // 2. Resumable per-account generation rebuild over `messages_by_account`.
        if state.rebuild_done {
            return Ok(RethreadStepOutcome {
                processed: 0,
                has_more: false,
                rebuild_finished: false,
            });
        }

        let accounts: Vec<String> = self
            .db
            .prepare("SELECT id FROM accounts WHERE id >= ?1 ORDER BY id ASC")?
            .query_map([&state.cursor_account_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;

        let tx = self.db.transaction()?;
        for (idx, account_id) in accounts.iter().enumerate() {
            let (after_at, after_id) = if *account_id == state.cursor_account_id {
                (state.cursor_received_at.as_str(), state.cursor_id.as_str())
            } else {
                ("", "")
            };
            let batch: Vec<(String, String, i64)> = if after_at.is_empty() {
                tx.prepare(
                    "SELECT id, received_at, threading_version FROM messages
                     WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
                     ORDER BY received_at ASC, id ASC LIMIT ?2",
                )?
                .query_map(params![account_id, limit_i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
            } else {
                tx.prepare(
                    "SELECT id, received_at, threading_version FROM messages
                     WHERE account_id = ?1 AND remote_state = 'present' AND id NOT IN (SELECT message_id FROM message_move_resolutions)
                       AND (received_at, id) > (?2, ?3)
                     ORDER BY received_at ASC, id ASC LIMIT ?4",
                )?
                .query_map(params![account_id, after_at, after_id, limit_i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
            };

            let mut processed = 0usize;
            if let Some(max_elapsed) = budget {
                let mut consumed = 0usize;
                for chunk in batch.chunks(RETHREAD_SUB_BATCH) {
                    let to_rebuild: Vec<String> = chunk
                        .iter()
                        .filter(|(_, _, ver)| *ver < state.generation)
                        .map(|(id, _, _)| id.clone())
                        .collect();
                    if !to_rebuild.is_empty() {
                        assign_conversations_in_tx(
                            &tx,
                            &to_rebuild,
                            state.policy,
                            state.generation,
                            true,
                        )?;
                        processed += to_rebuild.len();
                    }
                    consumed += chunk.len();
                    if consumed < batch.len() && started.elapsed() >= max_elapsed {
                        let (last_id, last_at, _) = &batch[consumed - 1];
                        tx.execute(
                            "UPDATE threading_state
                             SET cursor_account_id = ?1, cursor_received_at = ?2, cursor_id = ?3
                             WHERE id = 1",
                            params![account_id, last_at, last_id],
                        )?;
                        tx.commit()?;
                        return Ok(RethreadStepOutcome {
                            processed,
                            has_more: true,
                            rebuild_finished: false,
                        });
                    }
                }
            } else {
                let to_rebuild: Vec<String> = batch
                    .iter()
                    .filter(|(_, _, ver)| *ver < state.generation)
                    .map(|(id, _, _)| id.clone())
                    .collect();
                if !to_rebuild.is_empty() {
                    assign_conversations_in_tx(
                        &tx,
                        &to_rebuild,
                        state.policy,
                        state.generation,
                        true,
                    )?;
                    processed = to_rebuild.len();
                }
            }

            if batch.len() >= limit
                && let Some((last_id, last_at, _)) = batch.last()
            {
                tx.execute(
                    "UPDATE threading_state
                     SET cursor_account_id = ?1, cursor_received_at = ?2, cursor_id = ?3
                     WHERE id = 1",
                    params![account_id, last_at, last_id],
                )?;
                tx.commit()?;
                return Ok(RethreadStepOutcome {
                    processed,
                    has_more: true,
                    rebuild_finished: false,
                });
            }

            // Finished this account: reconcile any active outbox rows for it.
            rethread_outbox_for_account(
                &tx,
                &self.blobs,
                account_id,
                state.policy,
                state.generation,
            )?;

            if let Some(next_account) = accounts.get(idx + 1) {
                tx.execute(
                    "UPDATE threading_state
                     SET cursor_account_id = ?1, cursor_received_at = '', cursor_id = ''
                     WHERE id = 1",
                    [next_account],
                )?;
                if !batch.is_empty() {
                    tx.commit()?;
                    return Ok(RethreadStepOutcome {
                        processed,
                        has_more: true,
                        rebuild_finished: false,
                    });
                }
                // Empty account: keep advancing in the same transaction.
                continue;
            }

            // Reached the end of the final account.
            tx.execute(
                "UPDATE threading_state
                 SET rebuild_done = 1, cursor_account_id = '', cursor_received_at = '', cursor_id = ''
                 WHERE id = 1",
                [],
            )?;
            tx.commit()?;
            return Ok(RethreadStepOutcome {
                processed,
                has_more: false,
                rebuild_finished: true,
            });
        }

        // No accounts matched `>= cursor_account_id`: rebuild is complete.
        tx.execute(
            "UPDATE threading_state
             SET rebuild_done = 1, cursor_account_id = '', cursor_received_at = '', cursor_id = ''
             WHERE id = 1",
            [],
        )?;
        tx.commit()?;
        Ok(RethreadStepOutcome {
            processed: 0,
            has_more: false,
            // Only announce completion if an earlier step actually scanned an account;
            // a brand-new 0-account database should finish quietly without emitting a
            // synthetic MailStateChanged event on startup.
            rebuild_finished: !state.cursor_account_id.is_empty(),
        })
    }

    /// Threads up to `limit` present messages still on older rules, oldest
    /// first so parents precede replies, and returns how many it processed.
    #[cfg(test)]
    pub(crate) fn rethread_step(&mut self, limit: usize) -> Result<usize, AppError> {
        Ok(self.rethread_step_detailed(limit)?.processed)
    }

    /// Best-effort threading of just-stored rows. Threading is derived data:
    /// a failure here is dropped and the rows are retried by the next batch
    /// that touches them, so it can never fail a sync.
    pub(crate) fn thread_stored(&mut self, folder_id: &str, uid_validity: u32, uids: &[u32]) {
        if uids.is_empty() {
            return;
        }
        let ids = (|| -> Result<Vec<String>, AppError> {
            let sql = format!(
                "SELECT id FROM messages WHERE folder_id = ? AND uid_validity = ? AND conversation_id IS NULL
                 AND uid IN ({})",
                vec!["?"; uids.len()].join(",")
            );
            let mut values: Vec<Value> =
                vec![folder_id.to_owned().into(), i64::from(uid_validity).into()];
            values.extend(uids.iter().map(|uid| Value::from(i64::from(*uid))));
            Ok(self
                .db
                .prepare(&sql)?
                .query_map(params_from_iter(values), |row| row.get(0))?
                .collect::<Result<_, _>>()?)
        })();
        if let Ok(ids) = ids {
            let _ = assign_conversations(self, &ids);
        }
    }
}
