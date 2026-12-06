//! Shared application state across HTTP API, SSE, and Remote MCP handlers.

use std::sync::Arc;

use crate::auth::AuthStore;
use crate::auth::oidc::OidcAuthProvider;
use crate::config::ServerConfig;
use crate::mcp_http::McpSessionRegistry;
use crate::mcp_oauth_http::OAuthRateLimiter;
use crate::tenant_manager::TenantManager;

pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub auth: Arc<AuthStore>,
    pub oidc: Option<Arc<OidcAuthProvider>>,
    pub tenants: Arc<TenantManager>,
    pub mcp_sessions: McpSessionRegistry,
    pub dcr_rate_limiter: OAuthRateLimiter,
    pub oauth_token_rate_limiter: OAuthRateLimiter,
    pub oauth_revoke_rate_limiter: OAuthRateLimiter,
}

impl AppState {
    pub fn new(config: ServerConfig) -> Result<Arc<Self>, String> {
        let config = Arc::new(config);
        let oidc = match &config.oidc {
            Some(oidc_cfg) => Some(Arc::new(OidcAuthProvider::new(oidc_cfg.clone())?)),
            None => None,
        };
        let auth = Arc::new(AuthStore::open_with_key(
            &config.data_dir,
            config.auth_mode,
            oidc.is_some(),
            Some(&config.master_key),
        )?);
        let tenants = TenantManager::new(Arc::clone(&config))?;
        Ok(Arc::new(Self {
            config,
            auth,
            oidc,
            tenants,
            mcp_sessions: McpSessionRegistry::default(),
            dcr_rate_limiter: OAuthRateLimiter::dcr_default(),
            oauth_token_rate_limiter: OAuthRateLimiter::token_endpoint(),
            oauth_revoke_rate_limiter: OAuthRateLimiter::revoke_endpoint(),
        }))
    }
}
