//! One response owns its stream. A dropped response leaves a terminal,
//! session-scoped count of fully supplied messages, never a client receipt.
use super::{api_err, binary_body_response, require_authenticated_runtime};
use crate::{instance_runtime::InstanceRuntime, state::AppState};
use axum::{
    body::{Body, Bytes},
    extract::State,
    response::Response,
};
use http::{HeaderMap, Method, StatusCode};
use mailx_core::{AppError, BackupCopyRef, BackupQuery, ErrorCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatusRequest {
    request_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Download {
    request_id: Uuid,
    selection: Selection,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Selection {
    Eml {
        copy: BackupCopyRef,
    },
    Mbox {
        query: BackupQuery,
    },
    Attachment {
        copy: BackupCopyRef,
        index: usize,
        #[serde(default)]
        decrypt: bool,
    },
}
struct Status {
    session: String,
    started: Instant,
    total: usize,
    sent: usize,
    state: &'static str,
    ticket: Option<BackupQuery>,
}

impl Status {
    fn expire(&mut self) {
        if self.ticket.is_some() && self.started.elapsed().as_secs() >= 60 {
            self.ticket = None;
            self.state = "interrupted";
        }
    }
}

// Keep the ticket and its progress together. A slow snapshot after
// redemption is still preparing, and cannot be evicted as an old result.
#[derive(Default)]
pub(crate) struct Exports {
    statuses: Mutex<HashMap<Uuid, Status>>,
}
impl Exports {
    fn reserve(
        &self,
        id: Uuid,
        hash: &str,
        ticket: Option<BackupQuery>,
        total: usize,
    ) -> Result<(), AppError> {
        let mut map = self
            .statuses
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if map.contains_key(&id) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if map.len() >= 100 {
            for item in map.values_mut() {
                item.expire();
            }
            let oldest = map
                .iter()
                .filter(|(_, s)| matches!(s.state, "complete" | "interrupted"))
                .min_by_key(|(_, s)| s.started)
                .map(|(id, _)| *id)
                .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
            map.remove(&oldest);
        }
        map.insert(
            id,
            Status {
                session: hash.to_owned(),
                started: Instant::now(),
                total,
                sent: 0,
                state: if ticket.is_some() {
                    "preparing"
                } else {
                    "streaming"
                },
                ticket,
            },
        );
        Ok(())
    }
    pub(crate) fn issue(&self, hash: &str, query: BackupQuery) -> Result<Value, AppError> {
        if query.folder_id.is_none() || query.cursor.is_some() {
            return Err(AppError::validation("folderId"));
        }
        let id = Uuid::new_v4();
        self.reserve(id, hash, Some(query), 0)?;
        Ok(json!({"requestId":id}))
    }
    fn take(&self, hash: &str, id: Uuid) -> Option<Download> {
        let mut map = self.statuses.lock().ok()?;
        let status = map.get_mut(&id).filter(|s| s.session == hash)?;
        status.expire();
        Some(Download {
            request_id: id,
            selection: Selection::Mbox {
                query: status.ticket.take()?,
            },
        })
    }
    pub(crate) fn status(&self, hash: &str, req: StatusRequest) -> Result<Value, AppError> {
        let mut map = self
            .statuses
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let item = map
            .get_mut(&req.request_id)
            .filter(|s| s.session == hash)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        item.expire();
        Ok(json!({"state":item.state,"total":item.total,"sent":item.sent}))
    }
    fn start(&self, id: Uuid, session: &str, total: usize) -> Result<(), AppError> {
        let mut map = self
            .statuses
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let item = map
            .get_mut(&id)
            .filter(|s| s.state == "preparing" && s.ticket.is_none() && s.session == session)
            .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
        item.total = total;
        item.state = "streaming";
        Ok(())
    }
}

struct Preparing<'a>(&'a Exports, Uuid);
impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.0.statuses.lock()
            && let Some(s) = map.get_mut(&self.1)
            && s.state == "preparing"
        {
            s.state = "interrupted";
        }
    }
}

struct Stream {
    state: Arc<AppState>,
    runtime: Arc<InstanceRuntime>,
    hash: String,
    id: Uuid,
    keys: std::vec::IntoIter<BackupCopyRef>,
    single: Option<Bytes>,
    reader: Option<mailx_core::BackupBodyBinding>,
    emitted: usize,
}
impl Stream {
    fn mark(&self, status: &'static str) {
        if let Ok(mut map) = self.runtime.backup_exports.statuses.lock()
            && let Some(s) = map.get_mut(&self.id)
            && s.state == "streaming"
        {
            s.sent = self.emitted;
            s.state = status;
        }
    }
    async fn active(&self) -> Result<(), AppError> {
        let hash = self.hash.clone();
        if self
            .state
            .run_auth(move |auth| auth.session_is_active(&hash))
            .await
            .unwrap_or(false)
        {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::NotFound))
        }
    }
    async fn next_chunk(&mut self) -> Result<Option<Bytes>, AppError> {
        self.mark("streaming");
        let Some(key) = self.keys.next() else {
            self.mark("complete");
            return Ok(None);
        };
        self.active().await?;
        let data = match self.single.take() {
            Some(data) => data,
            None => {
                let copy = key.clone();
                self.runtime
                    .run_blocking(move |core| core.mail_backup_mbox_entry(&copy))
                    .await?
                    .into()
            }
        };
        let reader = self.reader.take();
        self.runtime
            .run_blocking(move |core| match reader {
                Some(binding) => binding.check(core),
                None => core.check_mail_backup_access(&key),
            })
            .await?;
        self.active().await?;
        self.emitted += 1;
        Ok(Some(data))
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.mark("interrupted")
    }
}

pub(super) async fn mbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> Response {
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::GET, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let Some(req) = runtime.backup_exports.take(&session.session_hash, id) else {
        return api_err(StatusCode::NOT_FOUND, AppError::new(ErrorCode::NotFound));
    };
    let _pending = Preparing(&runtime.backup_exports, id);
    prepare(state, runtime.clone(), session.session_hash, req, true)
        .await
        .unwrap_or_else(|_| api_err(StatusCode::NOT_FOUND, AppError::new(ErrorCode::NotFound)))
}

pub(super) async fn download(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (session, runtime) =
        match require_authenticated_runtime(&state, &Method::POST, &headers).await {
            Ok(p) => p,
            Err(r) => return r,
        };
    let Ok(req) = serde_json::from_slice::<Download>(&body) else {
        return api_err(StatusCode::BAD_REQUEST, AppError::validation("request"));
    };
    match prepare(state, runtime, session.session_hash, req, false).await {
        Ok(r) => r,
        Err(e) => api_err(
            if e.code == ErrorCode::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            },
            e,
        ),
    }
}
async fn prepare(
    state: Arc<AppState>,
    runtime: Arc<InstanceRuntime>,
    hash: String,
    req: Download,
    from_ticket: bool,
) -> Result<Response, AppError> {
    let (keys, name, mime, single, reader) = runtime
        .run_blocking(move |core| {
            Ok(match req.selection {
                Selection::Eml { copy } => {
                    let data = core.mail_backup_eml(&copy)?;
                    (
                        vec![copy],
                        String::from("mail.eml"),
                        "message/rfc822",
                        Some(Bytes::from(data)),
                        None,
                    )
                }
                Selection::Mbox { query } => (
                    core.mail_backup_export_selection(query)?,
                    String::from("mail.mbox"),
                    "application/mbox",
                    None,
                    None,
                ),
                Selection::Attachment {
                    copy,
                    index,
                    decrypt,
                } => {
                    let (file, reader) = core.backup_attachment(&copy, index, decrypt)?;
                    (
                        vec![copy],
                        file.info.file_name,
                        "application/octet-stream",
                        Some(Bytes::from(file.bytes)),
                        Some(reader),
                    )
                }
            })
        })
        .await?;
    if from_ticket {
        runtime
            .backup_exports
            .start(req.request_id, &hash, keys.len())?;
    } else {
        runtime
            .backup_exports
            .reserve(req.request_id, &hash, None, keys.len())?;
    }
    let stream = Stream {
        state,
        runtime,
        hash,
        id: req.request_id,
        keys: keys.into_iter(),
        single,
        reader,
        emitted: 0,
    };
    let body = futures_util::stream::try_unfold(stream, |mut stream| async move {
        let data = stream
            .next_chunk()
            .await
            .map_err(|_| std::io::Error::other("backup stream interrupted"))?;
        Ok::<_, std::io::Error>(data.map(|bytes| (bytes, stream)))
    });
    Ok(binary_body_response(
        StatusCode::OK,
        mime,
        Body::from_stream(body),
        Some(&name),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fix4_ticket_expires_and_cancelled_preparation_is_terminal() {
        for redeemed in [false, true] {
            let exports = Exports::default();
            let ticket = exports
                .issue(
                    "owner",
                    BackupQuery {
                        folder_id: Some("folder".into()),
                        ..Default::default()
                    },
                )
                .unwrap();
            let id = Uuid::parse_str(ticket["requestId"].as_str().unwrap()).unwrap();
            if redeemed {
                exports.take("owner", id).unwrap();
                drop(Preparing(&exports, id));
            } else {
                exports
                    .statuses
                    .lock()
                    .unwrap()
                    .get_mut(&id)
                    .unwrap()
                    .started -= std::time::Duration::from_secs(61);
            }
            assert_eq!(
                exports
                    .status("owner", StatusRequest { request_id: id })
                    .unwrap()["state"],
                "interrupted"
            );
            assert!(exports.take("owner", id).is_none());
        }
    }
    #[test]
    fn fix4_ticket_is_visible_during_preparation_and_bound_to_its_owner() {
        let exports = Exports::default();
        let ticket = exports
            .issue(
                "owner",
                BackupQuery {
                    folder_id: Some("f".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let id = Uuid::parse_str(ticket["requestId"].as_str().unwrap()).unwrap();
        let status = |owner| exports.status(owner, StatusRequest { request_id: id });
        assert!(status("other").is_err());
        assert_eq!(status("owner").unwrap()["state"], "preparing");
        assert!(exports.take("other", id).is_none());
        assert!(exports.take("owner", id).is_some());
        assert!(exports.take("owner", id).is_none());
        assert_eq!(status("owner").unwrap()["state"], "preparing");
        exports.start(id, "owner", 10).unwrap();
        assert_eq!(status("owner").unwrap()["state"], "streaming");
        assert!(exports.start(id, "owner", 2).is_err());
    }
}
