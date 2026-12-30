//! Shared application state across HTTP API, SSE, and Remote MCP handlers.

use std::sync::Arc;

use crate::auth::mcp_oauth::OAuthTokenError;
use crate::auth::{AuthError, AuthStore, CreatedSession, ValidatedSession};
use crate::config::ServerConfig;
use crate::instance::Instance;
use crate::instance_runtime::InstanceRuntime;
use crate::lifecycle::Lifecycle;
use crate::mcp_http::McpSessionRegistry;
use crate::mcp_oauth_http::OAuthRateLimiter;
use mailx_core::StartupStatus;

/// Web authentication failures need a different response from mailbox errors.
#[derive(Debug)]
pub(crate) enum RequestError {
    Auth(AuthError),
    App(mailx_core::AppError),
}

impl From<mailx_core::AppError> for RequestError {
    fn from(error: mailx_core::AppError) -> Self {
        Self::App(error)
    }
}

/// Shared instance database for blocking export tasks. Keep the instance lock alive
/// for detached work, without giving the worker access to authentication methods.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone)]
pub(crate) struct InstanceDatabase(Arc<AuthStore>);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl InstanceDatabase {
    pub(crate) fn with_connection<T>(
        &self,
        op: impl FnOnce(&rusqlite::Connection) -> T,
    ) -> Result<T, AuthError> {
        let conn = self.0.lock_conn()?;
        Ok(op(&conn))
    }
}

pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub branding: crate::web_branding::ResolvedWebBranding,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) exports: crate::attachment_export::Service,
    auth: Arc<AuthStore>,
    pub(crate) lifecycle: Arc<Lifecycle>,
    pub(crate) mcp_sessions: McpSessionRegistry,
    pub(crate) dcr_rate_limiter: OAuthRateLimiter,
    pub(crate) oauth_token_rate_limiter: OAuthRateLimiter,
    pub(crate) oauth_revoke_rate_limiter: OAuthRateLimiter,
    /// Process-wide notify-only update notice (`canInstall: false`).
    pub updater: Arc<crate::updater::Updater>,
}

/// Opening the instance can block on disk. Only the process still accepting
/// startup may release a registered owner's mailbox to the send workers.
pub struct PreparedApp {
    state: Arc<AppState>,
    registered: bool,
}

impl PreparedApp {
    pub fn start(self) -> Arc<AppState> {
        if self.registered {
            self.state.lifecycle.owner_registered(&self.state.auth);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.state.exports.start(Arc::downgrade(&self.state));
        self.state
    }
}

impl AppState {
    pub fn new(config: ServerConfig) -> Result<Arc<Self>, String> {
        Self::prepare(config).map(PreparedApp::start)
    }

    pub fn prepare(config: ServerConfig) -> Result<PreparedApp, String> {
        Self::prepare_with_updater(config, crate::updater::Updater::new(false))
    }

    /// Builds state with a supplied updater, so tests can drive its checks.
    pub fn with_updater(
        config: ServerConfig,
        updater: Arc<crate::updater::Updater>,
    ) -> Result<Arc<Self>, String> {
        Self::prepare_with_updater(config, updater).map(PreparedApp::start)
    }

    fn prepare_with_updater(
        config: ServerConfig,
        updater: Arc<crate::updater::Updater>,
    ) -> Result<PreparedApp, String> {
        let branding = config.web_branding.resolve()?;
        let instance = Instance::open(&config)?;
        let auth = Arc::new(instance.auth);
        let settings = auth.settings();
        if settings
            .values
            .access
            .origins()
            .any(|origin| origin == config.body_origin)
        {
            return Err("The mail body origin must differ from all workbench origins".into());
        }
        settings.values.network.apply();
        updater.set_enabled(settings.values.update_check_enabled);
        let registered = auth
            .has_owner()
            .map_err(|e| format!("check owner credentials: {}", e.message()))?;
        let config = Arc::new(config);
        let lifecycle = Lifecycle::new(instance.mail_dir, instance.vault);
        let state = Arc::new(Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            exports: crate::attachment_export::Service::new(
                config.clone(),
                InstanceDatabase(auth.clone()),
            ),
            config,
            branding,
            auth,
            lifecycle,
            mcp_sessions: McpSessionRegistry::default(),
            dcr_rate_limiter: OAuthRateLimiter::dcr_default(),
            oauth_token_rate_limiter: OAuthRateLimiter::token_endpoint(),
            oauth_revoke_rate_limiter: OAuthRateLimiter::revoke_endpoint(),
            updater,
        });
        Ok(PreparedApp { state, registered })
    }

    pub fn ready_runtime(&self) -> Option<Arc<InstanceRuntime>> {
        self.lifecycle.ready()
    }

    pub fn startup_status(&self) -> StartupStatus {
        self.lifecycle.status()
    }

    pub fn retry_startup(&self) -> StartupStatus {
        self.lifecycle.retry(&self.auth);
        self.startup_status()
    }

    pub(crate) fn instance_id(&self) -> uuid::Uuid {
        self.auth.instance_id
    }

    pub(crate) fn settings(&self) -> Arc<crate::auth::settings::InstanceSettings> {
        self.auth.settings()
    }

    pub(crate) async fn refresh_after_reset(self: &Arc<Self>) -> Result<(), AuthError> {
        let state = Arc::clone(self);
        self.run_auth(move |auth| auth.refresh_after_reset(&state))
            .await
    }

    pub fn public_origin(&self) -> String {
        self.settings().values.access.public_origin.clone()
    }

    pub(crate) fn mcp_resource(&self) -> String {
        self.settings().mcp_resource()
    }

    pub fn begin_shutdown(&self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.exports.stop();
        self.lifecycle.begin_shutdown();
    }

    /// Returns true when startup, queued work and OAuth have all settled.
    pub async fn shutdown(&self) -> bool {
        self.begin_shutdown();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (drained, ()) = tokio::join!(self.lifecycle.shutdown(), self.exports.drain());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let drained = self.lifecycle.shutdown().await;
        drained
    }

    /// Schedule the mailbox before the blocking job returns. The browser may have gone
    /// away by then, but the committed registration belongs to the process.
    pub(crate) async fn register_owner<T, F>(&self, register: F) -> Result<T, AuthError>
    where
        T: Send + 'static,
        F: FnOnce(&AuthStore) -> Result<T, AuthError> + Send + 'static,
    {
        let lifecycle = Arc::clone(&self.lifecycle);
        let store = Arc::clone(&self.auth);
        self.run_auth(move |auth| {
            let result = register(auth)?;
            lifecycle.owner_registered(&store);
            Ok(result)
        })
        .await
    }

    #[cfg(test)]
    pub(crate) fn with_test_mcp(
        config: ServerConfig,
        origin: &str,
        dcr_hosts: Option<&[&str]>,
    ) -> Arc<Self> {
        let state = Self::new(config).unwrap();
        state.auth.set_test_mcp(origin, dcr_hosts);
        state
    }

    #[cfg(test)]
    pub(crate) async fn test_owner(&self) -> CreatedSession {
        let owner = self
            .register_owner(|auth| Ok(auth.test_owner()))
            .await
            .unwrap();
        self.wait_for_runtime().await;
        owner
    }

    #[cfg(test)]
    async fn wait_for_runtime(&self) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while self.ready_runtime().is_none() {
                assert!(matches!(
                    self.startup_status(),
                    StartupStatus::Initializing { .. } | StartupStatus::Ready { .. }
                ));
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("owner runtime startup");
    }

    pub(crate) fn subscribe_session_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.auth.subscribe_session_changes()
    }

    pub(crate) fn subscribe_mcp_revocations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::auth::mcp_oauth::Revocation> {
        self.auth.subscribe_mcp_revocations()
    }

    /// Revoke grants from the session replaced by a successful login.
    pub(crate) async fn run_login<F>(
        &self,
        previous: Option<String>,
        login: F,
    ) -> Result<CreatedSession, AuthError>
    where
        F: FnOnce(&AuthStore, Option<&str>) -> Result<CreatedSession, AuthError> + Send + 'static,
    {
        let lifecycle = Arc::clone(&self.lifecycle);
        self.run_auth(move |auth| {
            let previous = previous.as_deref();
            let old = previous
                .map(|cookie| auth.validate_session(cookie))
                .transpose()?
                .flatten();
            let created = login(auth, previous)?;
            if let Some(session) = old
                && let Some(runtime) = lifecycle.ready()
            {
                runtime
                    .body_store
                    .revoke_sessions(|hash| hash == session.session_hash);
            }
            Ok(created)
        })
        .await
    }

    /// Keep revocation and grant cleanup in one task even if the HTTP client disconnects.
    pub(crate) async fn run_factor_change<T, F>(
        &self,
        session: ValidatedSession,
        change: F,
    ) -> Result<T, AuthError>
    where
        T: Send + 'static,
        F: FnOnce(&AuthStore, &ValidatedSession) -> Result<T, AuthError> + Send + 'static,
    {
        let lifecycle = Arc::clone(&self.lifecycle);
        self.run_auth(move |auth| {
            let result = change(auth, &session)?;
            if let Some(runtime) = lifecycle.ready() {
                runtime.body_store.revoke_all();
            }
            Ok(result)
        })
        .await
    }

    /// Runs a blocking auth operation off the async workers.
    ///
    /// `AuthStore` keeps one SQLite connection behind a mutex and hashes
    /// passwords with Argon2id, which is deliberately slow. Calling it straight
    /// from a handler would occupy a runtime thread and queue every other auth
    /// request behind the connection lock, so handlers go through here.
    pub async fn run_auth<T, F>(&self, op: F) -> Result<T, AuthError>
    where
        T: Send + 'static,
        F: FnOnce(&AuthStore) -> Result<T, AuthError> + Send + 'static,
    {
        let auth = Arc::clone(&self.auth);
        tokio::task::spawn_blocking(move || op(&auth))
            .await
            .map_err(|_| AuthError::Internal("auth task failed".to_owned()))?
    }

    /// [`Self::run_auth`] for the MCP OAuth store operations, which report
    /// their own error enum.
    pub async fn run_oauth_auth<T, F>(&self, op: F) -> Result<T, OAuthTokenError>
    where
        T: Send + 'static,
        F: FnOnce(&AuthStore) -> Result<T, OAuthTokenError> + Send + 'static,
    {
        let auth = Arc::clone(&self.auth);
        tokio::task::spawn_blocking(move || op(&auth))
            .await
            .map_err(|_| OAuthTokenError::Internal("auth task failed".to_owned()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn cancelled_registration_response_still_starts_one_mailbox() {
        let dir = crate::test_support::instance_dir();
        let config = ServerConfig::from_lookup(|key| {
            (key == "MAILX_DATA_DIR").then(|| dir.path().to_string_lossy().into_owned())
        })
        .unwrap();
        let state = AppState::new(config).unwrap();
        let (committed, wait_commit) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let request_state = Arc::clone(&state);
        let request = tokio::spawn(async move {
            request_state
                .register_owner(move |auth| {
                    auth.test_owner();
                    committed.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(10)).unwrap();
                    Ok(())
                })
                .await
        });
        wait_commit.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        state.wait_for_runtime().await;
        let runtime = state.ready_runtime().unwrap();
        let mut events = runtime.subscribe_sse();
        assert!(matches!(state.retry_startup(), StartupStatus::Ready { .. }));
        assert!(Arc::ptr_eq(&runtime, &state.ready_runtime().unwrap()));
        state.shutdown().await;
        assert!(state.ready_runtime().is_none());
        assert!(matches!(
            events.recv().await,
            Err(tokio::sync::broadcast::error::RecvError::Closed)
        ));
    }
}
