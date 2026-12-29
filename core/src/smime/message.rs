//! Detect, verify and decrypt a received RFC 5751 message. Failures are data,
//! not process errors: callers keep the original cached message readable.
use base64::{Engine, engine::general_purpose::STANDARD};

use super::certificate::LoadedCertificate;
use super::key::SmimePrivateKey;
use super::types::{
    SmimeDecryptedAttachment, SmimeDecryptedMessage, SmimeFailure, SmimeMessageResult,
    SmimeSignatureStatus,
};
use super::{cms, mime};

pub(crate) fn verify(
    raw: &[u8],
    trust: &cms::TrustStore,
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
    identities: &[(LoadedCertificate, SmimePrivateKey)],
    trust: &cms::TrustStore,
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
    let (text, _) = mime::decoded_mime_summary(&plaintext)?;
    let rendered = crate::diagnostics::addon(
        || crate::mail::render::render(&plaintext, "smime").ok(),
        || None,
    )
    .ok_or(SmimeFailure::InvalidMime)?;
    let mut attachments: Vec<SmimeDecryptedAttachment> = crate::diagnostics::addon(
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
    attachments.retain(|attachment| !super::is_protocol_mime(&attachment.mime_type));
    let attachment_count = attachments.len() as u32;
    Ok(SmimeMessageResult::Decrypted {
        message: SmimeDecryptedMessage {
            raw_mime_base64: STANDARD.encode(&plaintext),
            subject: mime::subject(&plaintext).or_else(|| mime::protected_subject(&plaintext)),
            text,
            html: rendered.sanitized_html,
            attachments,
            attachment_count,
            signature,
        },
    })
}
