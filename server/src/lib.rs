//! `mailx-server` library: the self-hosted, multi-tenant host for MailX.
//!
//! One process serves the browser workbench (`/api/v1`), a separate origin for
//! isolated mail bodies, and an optional Remote Streamable HTTP MCP endpoint.
//! Mail, storage, search, drafts, the send queue and the tool layer all come
//! from `mailx-core`; this crate owns instance authentication, tenant runtime
//! lifecycles, transport and deployment wiring.
//!
//! The binary (`src/main.rs`) only parses subcommands, installs signal handling
//! and binds the listeners. Keeping the routers in a library target lets
//! `tests/` drive [`api::router`] and [`body_server::router`] directly, so the
//! authentication, CSRF and tenant boundaries are covered end to end instead of
//! only through module-internal calls.

pub mod api;
pub mod auth;
pub mod body_server;
pub mod config;
mod env_loader;
pub(crate) mod mcp_http;
pub(crate) mod mcp_oauth_http;
pub(crate) mod secret_store;
pub mod state;
pub mod tenant_manager;
pub mod updater;
pub mod web_branding;
