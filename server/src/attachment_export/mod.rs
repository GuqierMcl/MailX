//! Server-only, single-owner export of explicitly selected attachments.
mod directory;
mod files;
mod history;
mod jobs;
mod locations;
mod migration;
mod removal;
mod settings;
mod shelving;
mod storage;
mod worker;

use crate::{
    api::{api_ok, auth_err_response, require_authenticated_session_only},
    auth::{AuthError, ValidatedSession},
    config::ServerConfig,
    state::{AppState, InstanceDatabase},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use directory::Directory;
use http::StatusCode;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

type Result<T> = std::result::Result<T, Failure>;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Failure {
    Invalid,
    Changed,
    Missing,
    Offline,
    Permission,
    Full,
    Unsupported,
    Storage,
    Conflict,
    Expired,
    Source,
    Busy,
    Unverified,
    Review,
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Conflict | Self::Changed | Self::Review => StatusCode::CONFLICT,
            Self::Missing => StatusCode::NOT_FOUND,
            Self::Expired => return auth_err_response(AuthError::Unauthenticated),
            Self::Permission => StatusCode::FORBIDDEN,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        let body = json!({
            "ok": false, "requestId": Uuid::new_v4().to_string(),
            "error": {"code":"attachment_export","field":self,"message":"Attachment export failed."}
        });
        (status, [("Cache-Control", "no-store")], Json(body)).into_response()
    }
}
impl From<rusqlite::Error> for Failure {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
impl From<std::io::Error> for Failure {
    fn from(err: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match err.kind() {
            NotFound => Self::Missing,
            AlreadyExists => Self::Conflict,
            PermissionDenied | ReadOnlyFilesystem => Self::Permission,
            StorageFull | QuotaExceeded => Self::Full,
            Unsupported => Self::Unsupported,
            _ => Self::Storage,
        }
    }
}
impl From<rustix::io::Errno> for Failure {
    fn from(err: rustix::io::Errno) -> Self {
        std::io::Error::from(err).into()
    }
}

fn immediate(db: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate)
}

const PAUSE_UNMOUNTED: &str = "UPDATE attachment_export_items SET status='waiting',wake=0
    WHERE status IN ('queued','running','waiting','cancelling') AND status IN ('queued','running')";

fn has_work(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM attachment_export_items
        WHERE status IN ('queued','running','waiting','cancelling'))",
        [],
        |r| r.get(0),
    )?)
}

fn prepare(db: &Connection) -> rusqlite::Result<()> {
    let tx = immediate(db)?;
    tx.execute_batch(include_str!("schema.sql"))?;
    tx.commit()
}

#[derive(Clone)]
pub(crate) struct Service {
    config: Arc<ServerConfig>,
    database: InstanceDatabase,
    available: bool,
    worker: Arc<worker::Worker>,
    mount_io: Arc<tokio::sync::Semaphore>,
    browsed: Arc<std::sync::Mutex<std::collections::VecDeque<Directory>>>,
}
impl Service {
    pub(crate) fn new(config: Arc<ServerConfig>, database: InstanceDatabase) -> Self {
        let worker = Arc::new(worker::Worker::default());
        let available = database
            .with_connection(|conn| {
                if prepare(conn).is_err() {
                    return false;
                }
                if config.export_dir.is_none() {
                    return conn.execute(PAUSE_UNMOUNTED, []).is_ok();
                }
                match has_work(conn) {
                    Ok(true) => worker.wake.notify_one(),
                    Ok(false) => (),
                    Err(_) => return false,
                }
                true
            })
            .unwrap_or(false);
        if !available {
            eprintln!("[mailx-server] attachment export storage unavailable");
        }
        Self {
            config,
            database,
            available,
            worker,
            browsed: Arc::default(),
            mount_io: Arc::new(tokio::sync::Semaphore::new(2)),
        }
    }
    // Call from blocking workers only. Never hold a DB guard across filesystem operations.
    fn db<T>(&self, op: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        if !self.available {
            return Err(Failure::Storage);
        }
        self.database
            .with_connection(op)
            .map_err(|_| Failure::Storage)?
    }
    fn write<T>(
        &self,
        session: &ValidatedSession,
        op: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        self.db(|conn| {
            let tx = immediate(conn)?;
            session
                .require_current(&tx, chrono::Utc::now().timestamp())
                .map_err(|_| Failure::Expired)?;
            let value = op(&tx)?;
            tx.commit()?;
            Ok(value)
        })
    }
}
#[derive(Clone)]
struct Access {
    state: Arc<AppState>,
    session: ValidatedSession,
    client_ip: String,
}
impl Access {
    async fn on_mount<T: Serialize + Send + 'static>(
        self,
        op: impl FnOnce(&Service, &ValidatedSession) -> Result<T> + Send + 'static,
    ) -> Result<Response> {
        Ok(api_ok(self.mount(op).await?))
    }
    // Keep the permit in the blocking closure even if the HTTP client leaves.
    async fn mount<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Service, &ValidatedSession) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let access = self.clone();
        let permit = self
            .state
            .exports
            .mount_io
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Failure::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let service = &access.state.exports;
            service.worker.check_stop()?;
            op(service, &access.session)
        })
        .await
        .map_err(|_| Failure::Storage)?
    }
    async fn run<T: Serialize + Send + 'static>(
        self,
        op: impl FnOnce(&Service, &ValidatedSession) -> Result<T> + Send + 'static,
    ) -> Result<Response> {
        let value = tokio::task::spawn_blocking(move || op(&self.state.exports, &self.session))
            .await
            .map_err(|_| Failure::Storage)??;
        Ok(api_ok(value))
    }
}
async fn authenticate(
    State(state): State<Arc<AppState>>,
    mut request: Request,
    next: Next,
) -> Response {
    let session =
        match require_authenticated_session_only(&state, request.method(), request.headers()).await
        {
            Ok(s) => s,
            Err(r) => return *r,
        };
    let peer = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|v| v.0);
    let client_ip = crate::api::extract_client_ip(
        request.headers(),
        peer,
        state.settings().access_for(request.headers()),
    );
    request.extensions_mut().insert(Access {
        client_ip,
        state,
        session,
    });
    next.run(request).await
}
pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/settings", get(settings::get).patch(settings::update))
        .route("/directories", get(settings::browse).post(settings::create))
        .route("/directories/favorites", get(settings::favorites))
        .route(
            "/directories/{id}/favorite",
            axum::routing::put(settings::favorite).delete(settings::favorite),
        )
        .route("/directories/test", post(settings::probe))
        .route("/migrations/preview", post(migration::preview))
        .route("/migrations", post(migration::apply))
        .route("/migrations/{id}/cleanup", post(migration::cleanup))
        .route("/files", get(files::list))
        .route("/files/verify", post(files::verify))
        .route("/files/preview-delete", post(removal::preview))
        .route("/files/delete", post(removal::delete))
        .route("/files/{id}/restore", post(removal::restore))
        .route("/jobs", get(history::list).post(jobs::submit))
        .route("/jobs/summary", get(history::summary))
        .route("/jobs/batch", post(jobs::batch))
        .route("/jobs/{id}", get(history::detail))
        .route(
            "/migrations/{id}/cleanup-candidates",
            get(migration::candidates),
        )
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/retry", post(jobs::retry))
        .route("/jobs/{id}/shelve", post(shelving::shelve))
        .route("/jobs/{id}/unshelve", post(shelving::unshelve))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .with_state(state)
}
