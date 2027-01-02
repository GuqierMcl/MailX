//! The event stream only invalidates these account-scoped snapshots. Readers
//! use one SQLite snapshot for the version, both queues and pending intents.
use super::Storage;
use crate::{
    AppError, ErrorCode, MoveBatch, MoveBatchCursor, MoveBatchKey, MoveBatchPage, MoveBatchQuery,
    MoveDetailPage, MoveDetailQuery, MoveFlagIntent, MoveItem, MoveItemState,
};
use rusqlite::{OptionalExtension, params};

pub(in crate::storage) const PAGE: &str = "SELECT batch_id,updated_at,CAST(result_version AS TEXT),
    total,executing,pending,unresolved,confirmed,returned,cancelled,unconfirmed,
    notice_claimed=0 AND unresolved+returned+unconfirmed>0
    FROM message_move_batches WHERE account_id=?1
    AND mailbox_source_id=(SELECT mailbox_source_id FROM accounts WHERE id=?1)
    AND (updated_at,batch_id)<(?2,?3) ORDER BY updated_at DESC,batch_id DESC LIMIT 51";

pub(in crate::storage) const ITEMS: &str = "SELECT v.message_id,m.subject,'executing',NULL
    FROM message_moves v JOIN messages m ON m.id=v.message_id AND m.account_id=v.account_id
      AND m.mailbox_source_id=v.mailbox_source_id
    WHERE v.batch_id=?1 AND v.message_id>?2 AND v.account_id=?3 AND v.mailbox_source_id=?4
    UNION ALL
    SELECT r.message_id,m.subject,r.state,r.reason FROM message_move_resolutions r
    JOIN messages m ON m.id=r.message_id AND m.account_id=r.account_id AND m.mailbox_source_id=r.mailbox_source_id
    WHERE r.batch_id=?1 AND r.message_id>?2 AND r.account_id=?3 AND r.mailbox_source_id=?4
    ORDER BY 1 LIMIT 51";

pub(in crate::storage) const ACTIONS: &str =
    "SELECT item_key FROM message_action_states WHERE message_id=?1 ORDER BY item_key";

pub(in crate::storage) const CONTENT: &str = "SELECT m.body_state='ready' AND b.message_id IS NOT NULL,
    m.body_state='ready' AND coalesce(b.is_partial=0 AND b.raw_size>0,0),m.body_retention='pinned',
    EXISTS(SELECT 1 FROM drafts WHERE source_email_id=m.id)
    FROM messages m LEFT JOIN message_bodies b ON b.message_id=m.id WHERE m.id=?1 AND m.id IN (SELECT message_id FROM message_move_resolutions)";

pub(in crate::storage) const EXPIRY: &str = "DELETE FROM message_move_batches WHERE batch_id IN (
    SELECT batch_id FROM message_move_batches WHERE account_id=?1 AND mailbox_source_id=?2
    AND executing=0 AND pending=0 AND unresolved=0 AND (returned+unconfirmed=0 OR notice_claimed=1)
    ORDER BY updated_at DESC,batch_id DESC LIMIT 16 OFFSET 100)";

impl Storage {
    pub(crate) fn move_batches(&self, query: &MoveBatchQuery) -> Result<MoveBatchPage, AppError> {
        let (stamp, id) = query
            .before
            .as_ref()
            .map(|c| (c.updated_at.as_str(), c.batch_id.as_str()))
            .unwrap_or(("9999-12-31T23:59:59.999Z", ""));
        let mut batches = self
            .db
            .prepare_cached(PAGE)?
            .query_map(params![query.account_id, stamp, id], |r| {
                Ok(MoveBatch {
                    batch_id: r.get(0)?,
                    updated_at: r.get(1)?,
                    version: r.get(2)?,
                    total: r.get(3)?,
                    executing: r.get(4)?,
                    pending: r.get(5)?,
                    unresolved: r.get(6)?,
                    confirmed: r.get(7)?,
                    returned: r.get(8)?,
                    cancelled: r.get(9)?,
                    unconfirmed: r.get(10)?,
                    needs_notice: r.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let next = if batches.len() > 50 {
            batches.pop();
            batches.last().map(|b| MoveBatchCursor {
                updated_at: b.updated_at.clone(),
                batch_id: b.batch_id.clone(),
            })
        } else {
            None
        };
        Ok(MoveBatchPage { batches, next })
    }

    pub(crate) fn move_details(&self, query: &MoveDetailQuery) -> Result<MoveDetailPage, AppError> {
        // The read pool holds a single WAL snapshot for the entire checkout.
        let tx = &self.db;
        let b = &query.batch;
        let source: String = tx
            .prepare_cached(
                "SELECT mailbox_source_id FROM message_move_batches
            WHERE batch_id=?1 AND account_id=?2 AND CAST(result_version AS TEXT)=?3
              AND mailbox_source_id=(SELECT mailbox_source_id FROM accounts WHERE id=?2)",
            )?
            .query_row(params![b.batch_id, b.account_id, b.version], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let mut items = tx
            .prepare_cached(ITEMS)?
            .query_map(
                params![
                    b.batch_id,
                    query.after.as_deref().unwrap_or_default(),
                    b.account_id,
                    source
                ],
                |r| {
                    let state = match r.get::<_, String>(2)?.as_str() {
                        "executing" => MoveItemState::Executing,
                        "pending" => MoveItemState::Pending,
                        _ => MoveItemState::Unresolved,
                    };
                    Ok(MoveItem {
                        email_id: r.get(0)?,
                        subject: r.get(1)?,
                        state,
                        reason: r.get(3)?,
                        has_body: false,
                        complete: false,
                        pinned: false,
                        has_draft: false,
                        action_ids: vec![],
                        flags: vec![],
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let next = if items.len() > 50 {
            items.pop();
            items.last().map(|i| i.email_id.clone())
        } else {
            None
        };
        for i in &mut items {
            if matches!(i.state, MoveItemState::Executing) {
                continue;
            }
            (i.has_body, i.complete, i.pinned, i.has_draft) =
                tx.prepare_cached(CONTENT)?.query_row([&i.email_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?;
            i.action_ids = tx
                .prepare_cached(ACTIONS)?
                .query_map([&i.email_id], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            i.flags = tx
                .prepare_cached(
                    "SELECT flag,wanted,CAST(operation_version AS TEXT) FROM flag_changes
                WHERE message_id=?1 AND state='pending' AND operation_version>0",
                )?
                .query_map([&i.email_id], |r| {
                    Ok(MoveFlagIntent {
                        flag: r.get(0)?,
                        wanted: r.get(1)?,
                        operation: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
        }
        Ok(MoveDetailPage { items, next })
    }

    pub(crate) fn claim_move_notice(&mut self, b: &MoveBatchKey) -> Result<bool, AppError> {
        let n=self.db.prepare_cached("UPDATE message_move_batches SET notice_claimed=1,
            result_version=result_version+1 WHERE batch_id=?1 AND account_id=?2 AND CAST(result_version AS TEXT)=?3
            AND mailbox_source_id=(SELECT mailbox_source_id FROM accounts WHERE id=?2)
            AND notice_claimed=0 AND unresolved+returned+unconfirmed>0")?
            .execute(params![b.batch_id,b.account_id,b.version])?;
        Ok(n == 1)
    }

    /// Visit one account per maintenance slice. Keep the cursor until its
    /// eligible history is within the limit, even across multiple pages.
    pub(crate) fn trim_move_history(&mut self, after: &str) -> Result<Option<String>, AppError> {
        let account: Option<(String, String)> = self
            .db
            .prepare_cached(
                "SELECT id,mailbox_source_id FROM accounts WHERE id>?1 ORDER BY id LIMIT 1",
            )?
            .query_row([after], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((id, source)) = account else {
            return Ok(None);
        };
        let n = self
            .db
            .prepare_cached(EXPIRY)?
            .execute(params![id, source])?;
        Ok(Some(if n == 16 { after.to_owned() } else { id }))
    }
}
