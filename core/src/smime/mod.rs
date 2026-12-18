//! S/MIME 3.2 (RFC 5751): X.509 identity management, CMS signing/encryption,
//! and safe MIME integration. Transport TLS remains a separate concern.
pub(crate) mod certificate;
pub(crate) mod cms;
pub(crate) mod compose;
mod message;
pub(crate) mod mime;
#[cfg(test)]
mod tests;
pub mod types;

pub(crate) use certificate::{LoadedCertificate, load, parse_der_chain};
pub(crate) use cms::trust_store;
pub(crate) use message::decrypt as decrypt_message;
pub use types::*;
