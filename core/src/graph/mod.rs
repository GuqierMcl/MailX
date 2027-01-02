//! Microsoft Graph REST API v1.0 protocol client for Outlook and Microsoft 365.
//!
//! All network calls travel through the account's [`crate::net::NetRoute`] with
//! zero direct fallback on proxy failure. OAuth Bearer tokens are strictly locked
//! to the registration's `base_url` origin and are never sent to pre-authenticated
//! attachment upload URLs.
mod delta;
mod folders;
mod http;
mod send;

pub(crate) use delta::{DeltaOutcome, GraphMessage, GraphMessageFilter, GraphRecipient};
pub(crate) use folders::GraphFolder;
pub(crate) use http::{GraphClient, GraphError, encode_path_segment};
pub(crate) use send::send_mail;

#[cfg(test)]
pub(crate) mod tests;
