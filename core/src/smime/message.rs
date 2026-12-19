//! Detect, verify and decrypt a received RFC 5751 message. Failures are data,
//! not process errors: callers keep the original cached message readable.
use base64::{Engine, engine::general_purpose::STANDARD};
use openssl::pkey::PKey;

use super::certificate::LoadedCertificate;
use super::types::{
    SmimeDecryptedAttachment, SmimeDecryptedMessage, SmimeFailure, SmimeMessageResult,
    SmimeSignatureStatus,
};
use super::{cms, mime};

pub(crate) fn verify(
    raw: &[u8],
    trust: &openssl::x509::store::X509Store,
) -> Result<SmimeMessageResult, SmimeFailure> {
    let Some(part) = mime::find_protected(raw)? else {
        return Ok(SmimeMessageResult::NotSmime);
    };
    match part {
        mime::ProtectedPart::Encrypted(_) => Ok(SmimeMessageResult::NotSmime),
        mime::ProtectedPart::Signed { content, signature } => Ok(SmimeMessageResult::Signed {
            signature: cms::verify_detached(
                &signature,
                &content,
                trust,
                mime::sender(raw).as_deref(),
            ),
        }),
    }
}

pub(crate) fn decrypt(
    raw: &[u8],
    identities: &[(LoadedCertificate, PKey<openssl::pkey::Private>)],
    trust: &openssl::x509::store::X509Store,
) -> Result<SmimeMessageResult, SmimeFailure> {
    let Some(part) = mime::find_protected(raw)? else {
        return Ok(SmimeMessageResult::NotSmime);
    };
    let mime::ProtectedPart::Encrypted(encrypted) = part else {
        return verify(raw, trust);
    };
    let plaintext = cms::decrypt(&encrypted, identities)?;
    if plaintext.len() > super::types::MAX_SMIME_PLAINTEXT_BYTES {
        return Err(SmimeFailure::DecryptFailed);
    }
    let signature = match mime::find_protected(&plaintext) {
        Ok(Some(mime::ProtectedPart::Signed { content, signature })) => cms::verify_detached(
            &signature,
            &content,
            trust,
            mime::sender(&plaintext).as_deref(),
        ),
        _ => SmimeSignatureStatus::Unsigned,
    };
    let (text, attachment_count) = mime::decoded_mime_summary(&plaintext)?;
    let rendered = crate::diagnostics::addon(
        || crate::mail::render::render(&plaintext, "smime").ok(),
        || None,
    )
    .ok_or(SmimeFailure::InvalidMime)?;
    let attachments = crate::diagnostics::addon(
        || crate::mail::render::attachment_contents(&plaintext).ok(),
        || None,
    )
    .ok_or(SmimeFailure::InvalidMime)?
    .into_iter()
    .map(|attachment| SmimeDecryptedAttachment {
        file_name: attachment.file_name,
        mime_type: attachment.mime_type,
        content_base64: STANDARD.encode(&attachment.bytes),
    })
    .collect();
    Ok(SmimeMessageResult::Decrypted {
        message: SmimeDecryptedMessage {
            raw_mime_base64: STANDARD.encode(&plaintext),
            subject: mime::subject(&plaintext),
            text,
            html: rendered.sanitized_html,
            attachments,
            attachment_count,
            signature,
        },
    })
}
