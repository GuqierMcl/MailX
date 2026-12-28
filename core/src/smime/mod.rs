//! S/MIME 3.2 (RFC 5751): X.509 identity management, CMS signing/encryption,
//! and safe MIME integration. Transport TLS remains a separate concern.
pub(crate) mod certificate;
pub(crate) mod cms;
pub(crate) mod compose;
pub(crate) mod key;
mod message;
pub(crate) mod mime;
pub(crate) mod pfx;
#[cfg(test)]
mod tests;
pub mod types;

pub(crate) use certificate::{LoadedCertificate, load, parse_der_chain};
pub(crate) use cms::trust_store;
pub(crate) use message::decrypt as decrypt_message;
pub use types::*;

/// CMS transport parts (`smime.p7s`, `smime.p7m`) carry S/MIME protocol data,
/// not user attachments. They stay in stored MIME so verification and
/// decryption work, but are hidden from attachment lists and forwarding.
pub(crate) fn is_protocol_mime(mime_type: &str) -> bool {
    let base = mime_type.split(';').next().unwrap_or_default().trim();
    matches!(
        base.to_ascii_lowercase().as_str(),
        "application/pkcs7-mime"
            | "application/x-pkcs7-mime"
            | "application/pkcs7-signature"
            | "application/x-pkcs7-signature"
    )
}
