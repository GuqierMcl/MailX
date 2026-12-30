//! Explicit acknowledgement for individual unverifiable writes and publications.
//! Never modify files, discard journals or schedule work here.
use super::*;
use axum::extract::Path;
use jobs::Selection;
use rusqlite::params;

pub(super) const ELIGIBLE: &str = "status IN ('failed','waiting')
    AND ((json_type(pending,'$.writing') IS 'text' AND status='failed')
    OR (json_type(pending,'$.temp') IS 'text' AND json_type(pending,'$.name') IS 'text'
    AND json_type(pending,'$.stamp') IS 'object'))";

pub(super) async fn shelve(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> Result<Response> {
    change(access, id, selection, true).await
}
pub(super) async fn unshelve(
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(selection): Json<Selection>,
) -> Result<Response> {
    change(access, id, selection, false).await
}
async fn change(
    access: Access,
    id: String,
    selection: Selection,
    shelve: bool,
) -> Result<Response> {
    let runtime = access.state.ready_runtime();
    access
        .run(move |service, session| {
            let _permit = service
                .worker
                .cleanup
                .try_read()
                .map_err(|_| Failure::Busy)?;
            let (changed, total) = service.write(session, |db| {
                let (scope, total) = selection.scope(db, &id)?;
                let ids = scope.ok_or(Failure::Invalid)?;
                let action = if shelve {
                    format!("SET status='shelved',error=NULL WHERE {ELIGIBLE}")
                } else {
                    "SET status='failed',error='unverified' WHERE status='shelved'".into()
                };
                let sql = format!(
                    "UPDATE attachment_export_items {action} AND job=?1
                AND id IN (SELECT value FROM json_each(?2))
                AND NOT EXISTS (SELECT 1 FROM attachment_export_hidden WHERE job=?1)"
                );
                let changed = db.execute(&sql, params![id, ids])?;
                if changed > 0 {
                    jobs::finish(db, &id)?;
                }
                Ok((changed, total))
            })?;
            if changed > 0
                && let Some(runtime) = runtime
            {
                runtime.emit_sse("attachment-export", json!({}));
            }
            Ok(json!({"id":id,"changed":changed,"skipped":total-changed}))
        })
        .await
}
