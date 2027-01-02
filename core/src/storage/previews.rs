//! Partial-fetch list previews, kept apart from the guarded full-body path.
//!
//! A preview only ever fills a row whose body has not been downloaded: once
//! `body_state` is `ready`, the preview written by `body_commit` is final.
use super::{
    Storage,
    bodies::{BodyIdentity, current, read_identity},
};
use crate::{AppError, mail::PreviewState};

/// One finished partial fetch. `preview` is `None` when the message parsed but
/// had nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewOutcome {
    pub(crate) identity: BodyIdentity,
    pub(crate) preview: Option<String>,
    pub(crate) list_unsubscribe: Option<String>,
    pub(crate) list_unsubscribe_post: Option<bool>,
}

/// What changed for the UI after a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewWritten {
    pub(crate) message_id: String,
    pub(crate) preview: String,
    pub(crate) state: PreviewState,
}

impl Storage {
    /// The subset of `message_ids` that still wants a partial fetch, with the
    /// identity needed to fetch it. Unknown, stale, vanished or already
    /// previewed rows are skipped.
    pub(crate) fn preview_targets(
        &self,
        message_ids: &[String],
    ) -> Result<Vec<BodyIdentity>, AppError> {
        if message_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids_json = serde_json::to_string(message_ids)
            .map_err(|_| crate::AppError::new(crate::ErrorCode::Internal))?;
        let mut stmt = self.db.prepare_cached(
            "SELECT m.id, m.preview_state, m.body_state, m.preview_version, m.account_id, m.preview
             FROM json_each(?1) j
             JOIN messages m ON m.id = j.value
             WHERE m.body_state <> 'ready'
               AND (m.preview_state = 'missing' OR (m.preview_version = 0 AND m.preview_state = 'ready'))
             ORDER BY j.key",
        )?;
        let candidates: Vec<(String, String, i64, String, String)> = stmt
            .query_map([ids_json], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let mut backend_cache: std::collections::HashMap<String, bool> =
            std::collections::HashMap::new();
        let mut targets = Vec::with_capacity(candidates.len());
        for (id, preview_state, preview_version, account_id, preview) in candidates {
            let wanted = if preview_state == "missing" {
                true
            } else if preview_version == 0 && preview_state == "ready" {
                let is_imap = *backend_cache.entry(account_id.clone()).or_insert_with(|| {
                    self.account_backend(&account_id).is_ok_and(|profile| {
                        profile.backend == crate::accounts::backend::MailBackend::ImapSmtp
                    })
                });
                is_imap && crate::mail::preview::looks_like_undecoded_base64_preview(&preview)
            } else {
                false
            };
            if wanted && let Some(identity) = read_identity(&self.db, &id)? {
                targets.push(identity);
            }
        }
        Ok(targets)
    }

    /// Persist finished fetches in one transaction. Rows whose identity moved
    /// on (UIDVALIDITY reset, account edit, removal) or whose body arrived in
    /// the meantime are left alone and left out of the result.
    pub(crate) fn preview_commit(
        &mut self,
        outcomes: &[PreviewOutcome],
    ) -> Result<Vec<PreviewWritten>, AppError> {
        let tx = self.db.transaction()?;
        let mut written = Vec::new();
        for outcome in outcomes {
            if !current(&tx, &outcome.identity)? {
                continue;
            }
            let (preview, state, value) = match &outcome.preview {
                Some(text) => (text.as_str(), PreviewState::Ready, "ready"),
                None => ("", PreviewState::Failed, "failed"),
            };
            let changed = tx.execute(
                "UPDATE messages SET
                    preview = ?2,
                    preview_state = ?3,
                    preview_version = 1,
                    list_unsubscribe = COALESCE(NULLIF(list_unsubscribe, ''), ?4, list_unsubscribe)
                 WHERE id = ?1 AND body_state != 'ready'",
                rusqlite::params![
                    outcome.identity.message_id,
                    preview,
                    value,
                    outcome.list_unsubscribe,
                ],
            )?;
            if changed > 0 {
                super::messages::upsert_unsubscribe_post(
                    &tx,
                    &outcome.identity.message_id,
                    outcome.list_unsubscribe_post,
                )?;
                super::search_index::refresh_message(&tx, &outcome.identity.message_id)?;
                written.push(PreviewWritten {
                    message_id: outcome.identity.message_id.clone(),
                    preview: preview.to_owned(),
                    state,
                });
            }
        }
        tx.commit()?;
        Ok(written)
    }
}

#[cfg(test)]
mod tests;
