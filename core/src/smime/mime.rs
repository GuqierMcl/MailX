//! RFC 5751 MIME construction and detection. Signed content is kept byte-for-
//! byte; only the transport encoding of the CMS part is base64.
use base64::{Engine, engine::general_purpose::STANDARD};
use mail_parser::{MessageParser, MimeHeaders};

use super::types::{SmimeCipher, SmimeDigest, SmimeFailure};

const MICALG: [(&str, &str); 3] = [
    ("sha256", "sha-256"),
    ("sha384", "sha-384"),
    ("sha512", "sha-512"),
];

fn invalid() -> SmimeFailure {
    SmimeFailure::InvalidMime
}

#[derive(Debug)]
struct Header<'a> {
    name: String,
    raw: &'a [u8],
}

fn split_headers(raw: &[u8]) -> Result<(Vec<Header<'_>>, &[u8]), SmimeFailure> {
    let separator = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| (index, 4))
        .or_else(|| {
            raw.windows(2)
                .position(|window| window == b"\n\n")
                .map(|index| (index, 2))
        })
        .ok_or_else(invalid)?;
    let head = &raw[..separator.0];
    let body = &raw[separator.0 + separator.1..];
    let mut headers = Vec::new();
    let mut start = 0;
    while start < head.len() {
        let mut cursor = start;
        let stop = loop {
            let Some(offset) = head[cursor..]
                .windows(2)
                .position(|window| window == b"\r\n")
            else {
                break head.len();
            };
            let end = cursor + offset + 2;
            if end < head.len() && matches!(head[end], b' ' | b'\t') {
                cursor = end;
                continue;
            }
            break end;
        };
        if stop == start {
            break;
        }
        let line = &head[start..stop];
        let colon = line
            .iter()
            .position(|byte| *byte == b':')
            .ok_or_else(invalid)?;
        headers.push(Header {
            name: String::from_utf8_lossy(&line[..colon])
                .trim()
                .to_ascii_lowercase(),
            raw: line,
        });
        start = stop;
    }
    Ok((headers, body))
}

fn parameter<'a>(headers: &[Header<'a>], header: &str, key: &str) -> Option<&'a str> {
    let content_type = headers.iter().find(|entry| entry.name == header)?.raw;
    let text = std::str::from_utf8(content_type).ok()?;
    let (_, parameters) = text.split_once(':')?;
    parameters.split(';').skip(1).find_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case(key)
            .then(|| value.trim().trim_matches('"'))
    })
}

fn append_header(out: &mut Vec<u8>, name: &str, value: &str) {
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b": ");
    out.extend_from_slice(value.as_bytes());
    out.extend_from_slice(b"\r\n");
}

/// Outer RFC 5322 headers. The Subject stays readable because standard
/// S/MIME encrypts only the MIME body; hiding it in the outer header made
/// recipients see `...` instead of the subject. For clients that support
/// protected headers the real Subject also travels inside the encrypted
/// entity (see [`protected_entity`]).
fn outer_headers(headers: &[Header<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut version = false;
    for header in headers {
        if header.name.starts_with("content-") {
            continue;
        }
        if header.name == "mime-version" {
            version = true;
        }
        out.extend_from_slice(header.raw);
        if !header.raw.ends_with(b"\r\n") {
            out.extend_from_slice(b"\r\n");
        }
    }
    if !version {
        out.extend_from_slice(b"MIME-Version: 1.0\r\n");
    }
    out
}

fn boundary(content: &[u8]) -> String {
    loop {
        let candidate = format!("----=_MailX_{}", uuid::Uuid::new_v4().simple());
        if !content
            .windows(candidate.len())
            .any(|window| window == candidate.as_bytes())
        {
            return candidate;
        }
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    STANDARD
        .encode(bytes)
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn decode_base64(body: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    let compact: Vec<u8> = body
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    STANDARD.decode(compact).map_err(|_| invalid())
}

fn digest_parameter(digest: SmimeDigest) -> &'static str {
    MICALG
        .iter()
        .find(|(internal, _)| match digest {
            SmimeDigest::Sha256 => *internal == "sha256",
            SmimeDigest::Sha384 => *internal == "sha384",
            SmimeDigest::Sha512 => *internal == "sha512",
        })
        .map(|(_, oid)| *oid)
        .unwrap_or("sha-256")
}

/// Builds the exact MIME entity that `multipart/signed` protects. CMS must
/// sign these bytes, not the enclosing RFC 5322 headers.
pub(crate) fn signed_entity(mime: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    let (headers, body) = split_headers(mime)?;
    let mut entity = Vec::new();
    for header in headers
        .iter()
        .filter(|header| header.name.starts_with("content-"))
    {
        entity.extend_from_slice(header.raw);
        if !header.raw.ends_with(b"\r\n") {
            entity.extend_from_slice(b"\r\n");
        }
    }
    entity.extend_from_slice(b"\r\n");
    entity.extend_from_slice(body);
    Ok(entity)
}

/// Headers repeated inside the encrypted entity (the protected-headers
/// convention used by Thunderbird and other S/MIME clients).
const PROTECTED_HEADERS: [&str; 5] = ["subject", "from", "to", "cc", "reply-to"];

/// Builds the content entity that is encrypted (or signed then encrypted):
/// its `Content-*` headers, the protected addressing/subject headers, and the
/// body. `protected-headers="v1"` on Content-Type tells supporting clients
/// that the repeated headers inside the encryption are authoritative.
pub(crate) fn protected_entity(mime: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    let (headers, body) = split_headers(mime)?;
    let mut entity = Vec::new();
    let mut marked = false;
    for header in headers
        .iter()
        .filter(|header| header.name.starts_with("content-"))
    {
        if header.name == "content-type" && !marked {
            marked = true;
            let trimmed = header.raw.strip_suffix(b"\r\n").unwrap_or(header.raw);
            let trimmed = trimmed.strip_suffix(b"\n").unwrap_or(trimmed);
            entity.extend_from_slice(trimmed);
            entity.extend_from_slice(b"; protected-headers=\"v1\"\r\n");
        } else {
            entity.extend_from_slice(header.raw);
            if !header.raw.ends_with(b"\r\n") {
                entity.extend_from_slice(b"\r\n");
            }
        }
    }
    for name in PROTECTED_HEADERS {
        for header in headers.iter().filter(|header| header.name == name) {
            entity.extend_from_slice(header.raw);
            if !header.raw.ends_with(b"\r\n") {
                entity.extend_from_slice(b"\r\n");
            }
        }
    }
    entity.extend_from_slice(b"\r\n");
    entity.extend_from_slice(body);
    Ok(entity)
}

/// The `multipart/signed` MIME entity without outer message headers: what a
/// recipient decrypts inside an EnvelopedData payload.
pub(crate) fn signed_part(entity: &[u8], signature: &[u8], digest: SmimeDigest) -> Vec<u8> {
    let boundary = boundary(entity);
    let mut out = Vec::new();
    append_header(
        &mut out,
        "Content-Type",
        &format!(
            "multipart/signed; micalg={}; protocol=\"application/pkcs7-signature\"; boundary=\"{boundary}\"",
            digest_parameter(digest)
        ),
    );
    out.extend_from_slice(
        format!("\r\nThis is an S/MIME signed message (RFC 5751)\r\n--{boundary}\r\n").as_bytes(),
    );
    out.extend_from_slice(entity);
    out.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"smime.p7s\"\r\n\r\n").as_bytes());
    out.extend_from_slice(encode_base64(signature).as_bytes());
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

/// Wraps an already-signed MIME entity in a detached CMS signature part.
pub(crate) fn sign(
    mime: &[u8],
    entity: &[u8],
    signature: &[u8],
    digest: SmimeDigest,
) -> Result<Vec<u8>, SmimeFailure> {
    let (headers, _) = split_headers(mime)?;
    let mut out = outer_headers(&headers);
    out.extend_from_slice(&signed_part(entity, signature, digest));
    Ok(out)
}

/// Wraps a CMS EnvelopedData payload in an `application/pkcs7-mime` message.
pub(crate) fn encrypt(
    mime: &[u8],
    encrypted: &[u8],
    cipher: SmimeCipher,
) -> Result<Vec<u8>, SmimeFailure> {
    let (headers, _) = split_headers(mime)?;
    let algorithm = match cipher {
        SmimeCipher::Aes128Cbc => "aes-128-cbc",
        SmimeCipher::Aes256Cbc => "aes-256-cbc",
    };
    let mut out = outer_headers(&headers);
    append_header(
        &mut out,
        "Content-Type",
        &format!(
            "application/pkcs7-mime; smime-type=\"enveloped-data\"; name=\"smime.p7m\"; smime-cipher={algorithm}"
        ),
    );
    append_header(&mut out, "Content-Transfer-Encoding", "base64");
    append_header(
        &mut out,
        "Content-Disposition",
        "attachment; filename=\"smime.p7m\"",
    );
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(encode_base64(encrypted).as_bytes());
    out.extend_from_slice(b"\r\n");
    Ok(out)
}

#[derive(Debug)]
pub(crate) enum ProtectedPart {
    Encrypted(Vec<u8>),
    Signed {
        content: Vec<u8>,
        signature: Vec<u8>,
    },
}

fn multipart_parts(body: &[u8], boundary: &str) -> Result<Vec<Vec<u8>>, SmimeFailure> {
    let marker = format!("--{boundary}").into_bytes();
    let mut starts = Vec::new();
    let mut offset = 0;
    while let Some(relative) = body[offset..]
        .windows(marker.len())
        .position(|window| window == marker)
    {
        let start = offset + relative;
        starts.push(start);
        offset = start + marker.len();
    }
    if starts.len() < 2 {
        return Err(invalid());
    }
    let mut parts = Vec::new();
    for pair in starts.windows(2) {
        let mut part = &body[pair[0] + marker.len()..pair[1]];
        part = part
            .strip_prefix(b"\r\n")
            .or_else(|| part.strip_prefix(b"\n"))
            .unwrap_or(part);
        part = part
            .strip_suffix(b"\r\n")
            .or_else(|| part.strip_suffix(b"\n"))
            .unwrap_or(part);
        parts.push(part.to_vec());
    }
    Ok(parts)
}

/// Header-only S/MIME detection for legacy cached messages whose
/// `message_parts` rows predate storing protocol parts. Reads only the top
/// level Content-Type header, never the full MIME tree.
pub(crate) fn is_protected_headers(raw: &[u8]) -> bool {
    let Ok((headers, _)) = split_headers(raw) else {
        return false;
    };
    let Some(header) = headers.iter().find(|header| header.name == "content-type") else {
        return false;
    };
    let value = String::from_utf8_lossy(header.raw);
    let Some((_, value)) = value.split_once(':') else {
        return false;
    };
    let normalized = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    normalized.starts_with("application/pkcs7-mime")
        || normalized.starts_with("application/x-pkcs7-mime")
        || (normalized.starts_with("multipart/signed")
            && parameter(&headers, "content-type", "protocol").is_some_and(|protocol| {
                protocol.eq_ignore_ascii_case("application/pkcs7-signature")
                    || protocol.eq_ignore_ascii_case("application/x-pkcs7-signature")
            }))
}

/// Recognizes the two RFC 5751 top-level forms. No recursive MIME traversal is
/// needed: encryption wraps the signed entity as a whole.
pub(crate) fn find_protected(raw: &[u8]) -> Result<Option<ProtectedPart>, SmimeFailure> {
    let Some(message) = MessageParser::default().parse(raw) else {
        return Err(invalid());
    };
    let root = message.parts.first().ok_or_else(invalid)?;
    let media = root
        .content_type()
        .map(|content_type| {
            format!(
                "{}/{}",
                content_type.ctype(),
                content_type.subtype().unwrap_or_default()
            )
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (headers, body) = split_headers(raw)?;
    if media == "application/pkcs7-mime" {
        let kind = parameter(&headers, "content-type", "smime-type").unwrap_or_default();
        if kind.eq_ignore_ascii_case("enveloped-data") {
            return decode_base64(body).map(|bytes| Some(ProtectedPart::Encrypted(bytes)));
        }
        return Ok(None);
    }
    if media == "multipart/signed" {
        let protocol = parameter(&headers, "content-type", "protocol").unwrap_or_default();
        if !protocol.eq_ignore_ascii_case("application/pkcs7-signature") {
            return Ok(None);
        }
        let boundary = parameter(&headers, "content-type", "boundary").ok_or_else(invalid)?;
        let parts = multipart_parts(body, boundary)?;
        if parts.len() != 2 {
            return Err(invalid());
        }
        let (_, signature_body) = split_headers(&parts[1])?;
        return Ok(Some(ProtectedPart::Signed {
            content: parts[0].clone(),
            signature: decode_base64(signature_body)?,
        }));
    }
    Ok(None)
}

pub(crate) fn sender(raw: &[u8]) -> Option<String> {
    let message = MessageParser::default().parse(raw)?;
    message
        .from()?
        .first()?
        .address
        .as_deref()
        .map(str::to_owned)
}

pub(crate) fn subject(raw: &[u8]) -> Option<String> {
    MessageParser::default()
        .parse(raw)?
        .subject()
        .map(str::to_owned)
}

/// Subject from protected headers inside a decrypted signed entity when the
/// outer decrypted Content-Type is `multipart/signed`.
pub(crate) fn protected_subject(raw: &[u8]) -> Option<String> {
    match find_protected(raw) {
        Ok(Some(ProtectedPart::Signed { content, .. })) => subject(&content),
        _ => None,
    }
}

pub(crate) fn decoded_mime_summary(raw: &[u8]) -> Result<(String, u32), SmimeFailure> {
    if raw.len() > super::types::MAX_SMIME_PLAINTEXT_BYTES {
        return Err(SmimeFailure::DecryptFailed);
    }
    let message = MessageParser::default().parse(raw).ok_or_else(invalid)?;
    let text = message
        .text_body
        .first()
        .and_then(|id| message.parts.get(*id as usize))
        .and_then(|part| match &part.body {
            mail_parser::PartType::Text(text) => Some(text.as_ref().to_owned()),
            _ => None,
        })
        .unwrap_or_default();
    let attachments = message.attachments.len() as u32;
    Ok((text, attachments))
}
