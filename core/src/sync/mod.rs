//! Background synchronization with mail servers.

pub(crate) mod backfill;
pub(crate) mod bodies;
pub(crate) mod cadence;
pub(crate) mod diagnostics;
pub(crate) mod ews;
pub(crate) mod ews_push;
pub(crate) mod folders;
pub(crate) mod graph;
pub(crate) mod headers;
mod held;
pub(crate) mod idle;
pub(crate) mod manager;
pub(crate) mod messages;
mod move_checks;
pub(crate) mod pop3;
pub(crate) mod previews;
pub(crate) mod sign_in;
pub(crate) mod writeback;
