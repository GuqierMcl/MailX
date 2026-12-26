//! Shared application state across HTTP API, SSE, and Remote MCP handlers.

use std::sync::Arc;

use crate::auth::mcp_oauth::OAuthTokenError;
use crate::auth::oidc::OidcAuthProvider;
use crate::auth::{AuthError, AuthStore, CreatedSession, ValidatedSession};
use crate::config::ServerConfig;
use crate::mcp_http::McpSessionRegistry;
use crate::mcp_oauth_http::OAuthRateLimiter;
use crate::tenant_manager::TenantManager;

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

pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub branding: crate::web_branding::ResolvedWebBranding,
    auth: Arc<AuthStore>,
    pub oidc: Option<Arc<OidcAuthProvider>>,
    pub tenants: Arc<TenantManager>,
    pub(crate) mcp_sessions: McpSessionRegistry,
    pub(crate) dcr_rate_limiter: OAuthRateLimiter,
    pub(crate) oauth_token_rate_limiter: OAuthRateLimiter,
    pub(crate) oauth_revoke_rate_limiter: OAuthRateLimiter,
    /// Process-wide notify-only update notice (`canInstall: false`).
    pub updater: Arc<crate::updater::Updater>,
}

impl AppState {
    pub fn new(config: ServerConfig) -> Result<Arc<Self>, String> {
        let updater = crate::updater::Updater::new(config.update_check_enabled);
        Self::with_updater(config, updater)
    }

    /// Builds state with a supplied updater, so tests can drive its checks.
    pub fn with_updater(
        config: ServerConfig,
        updater: Arc<crate::updater::Updater>,
    ) -> Result<Arc<Self>, String> {
        let branding = config.web_branding.resolve(
            config
                .public_origin_explicit
                .then_some(config.public_origin.as_str()),
        )?;
        let config = Arc::new(config);
        let oidc = match &config.oidc {
            Some(oidc_cfg) => Some(Arc::new(OidcAuthProvider::new(oidc_cfg.clone())?)),
            None => None,
        };
        let auth = Arc::new(AuthStore::open_with_key(
            &config.data_dir,
            Some(&config.master_key),
        )?);
        if config.auth_mode.allows_local() {
            auth.has_local_admin()
                .map_err(|e| format!("check local admin: {}", e.message()))?;
        }
        let tenants = TenantManager::new(Arc::clone(&config))?;
        Ok(Arc::new(Self {
            config,
            branding,
            auth,
            oidc,
            tenants,
            mcp_sessions: McpSessionRegistry::default(),
            dcr_rate_limiter: OAuthRateLimiter::dcr_default(),
            oauth_token_rate_limiter: OAuthRateLimiter::token_endpoint(),
            oauth_revoke_rate_limiter: OAuthRateLimiter::revoke_endpoint(),
            updater,
        }))
    }

    pub(crate) fn subscribe_session_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.auth.subscribe_session_changes()
    }

    /// Clean up grants from the session replaced by a successful login, even
    /// when the new login belongs to a different tenant.
    pub(crate) async fn run_login<F>(
        &self,
        previous: Option<String>,
        login: F,
    ) -> Result<CreatedSession, AuthError>
    where
        F: FnOnce(&AuthStore, Option<&str>) -> Result<CreatedSession, AuthError> + Send + 'static,
    {
        let tenants = Arc::clone(&self.tenants);
        self.run_auth(move |auth| {
            let previous = previous.as_deref();
            let old = previous
                .map(|cookie| auth.validate_session(cookie))
                .transpose()?
                .flatten();
            let created = login(auth, previous)?;
            if let Some(session) = old
                && let Some(runtime) = tenants.get_if_open(&session.user.id)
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
        let tenants = Arc::clone(&self.tenants);
        self.run_auth(move |auth| {
            let result = change(auth, &session)?;
            if let Some(runtime) = tenants.get_if_open(&session.user.id) {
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
