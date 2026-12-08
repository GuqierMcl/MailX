//! Bounded reception of one complete message on a disposable IMAP connection.
//!
//! async-imap expands its response buffer from an untrusted literal declaration.
//! This path frames responses itself before passing a complete, bounded response
//! to the existing IMAP parser. It never feeds body responses to that buffer.

use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use async_imap::imap_proto::{AttributeValue, MessageSection, Response, SectionPath, Status};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use super::{COMMAND_TIMEOUT, ImapError, ImapLogin, Session};
#[cfg(test)]
use crate::accounts::types::TlsMode;
use crate::mail::render::MAX_MESSAGE_BYTES;
#[cfg(test)]
use crate::net::BoxedStream;
use crate::net::NetRoute;

mod receive;
pub(super) use receive::{PlaintextGate, ReceiveGuard};
pub(super) const MAX_CONTROL_BYTES: usize = 1024 * 1024;
pub(super) const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_NESTING: usize = 32;
pub(super) const READ_CHUNK: usize = 8 * 1024;
const MAX_BODY_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The dedicated body connection uses the same route, TLS, greeting and login
/// implementation as synchronization, with a receive gate on every plaintext
/// phase. It does not alter the long-lived synchronization connection.
pub(crate) async fn open_body_session(
    route: &NetRoute,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    Box::pin(super::with_resolved_login(
        route,
        login,
        |login| async move {
            let guard = ReceiveGuard::default();
            let result = async {
                // Unlike header sync, the body connection keeps its receive gate for
                // EXAMINE and MIME transfer as well as authentication.
                let (client, _gate) =
                    Box::pin(super::connect_client(route, &login, &guard)).await?;
                let mut session = Box::pin(super::authenticate(client, &login)).await?;
                session.body_guard = Some(guard.clone());
                Ok(session)
            }
            .await;
            guard.check(result)
        },
    ))
    .await
}

#[cfg(test)]
pub(crate) async fn test_body_session(
    stream: BoxedStream,
    login: &ImapLogin,
) -> Result<Session, ImapError> {
    let guard = ReceiveGuard::default();
    let (stream, _) = guard.wrap(stream);
    let result = super::test_session(stream, login).await.map(|mut session| {
        session.body_guard = Some(guard.clone());
        session
    });
    guard.check(result)
}

impl Session {
    /// Fetches a complete message without changing its read flag. The caller
    /// must first EXAMINE and validate UIDVALIDITY on this independent session.
    ///
    /// `open_body_session` places a receiving gate beneath the library parser.
    /// It validates literal sizes before exposing declarations and never reads
    /// beyond a response boundary. Thus EXAMINE leaves no hidden buffered tail
    /// when this collector takes over. Consuming the session ensures that an
    /// interrupted or rejected body transfer can never contaminate later work.
    #[cfg(test)]
    pub(crate) async fn fetch_message(
        self,
        uid: u32,
        size: Option<u64>,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        self.fetch_message_limited(uid, size, MAX_MESSAGE_BYTES)
            .await
    }

    /// Examines `remote_name` in read-only mode, verifies `uid_validity`, and
    /// fetches up to `payload_limit` bytes. Returns `Ok(None)` when the folder
    /// generation changed or the message UID disappeared.
    pub(crate) async fn examine_and_fetch_limited(
        mut self,
        remote_name: &str,
        uid_validity: u32,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        if self.examine(remote_name).await?.uid_validity != uid_validity {
            return Ok(None);
        }
        self.fetch_message_limited(uid, size, payload_limit).await
    }

    /// The notification path supplies a smaller payload cap. The cap is
    /// enforced against untrusted literal declarations before allocation,
    /// independently of the server's stored RFC822.SIZE hint.
    pub(crate) async fn fetch_message_limited(
        mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        self.fetch_message_limited_reusing(uid, size, payload_limit)
            .await
    }

    pub(crate) async fn fetch_message_content_reusing(
        &mut self,
        uid: u32,
        size: Option<u64>,
        has_attachment: bool,
        force_full: bool,
    ) -> Result<Option<FetchedBody>, ImapError> {
        if !force_full
            && ((has_attachment && size.unwrap_or(u64::MAX) >= 96 * 1024)
                || size.is_some_and(|size| size >= 256 * 1024))
        {
            match self
                .fetch_partial_message(uid, size, MAX_MESSAGE_BYTES)
                .await
            {
                Ok(Some(body)) => return Ok(Some(body)),
                Ok(None) | Err(ImapError::Rejected) => {}
                Err(error) => return Err(error),
            }
        }
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        self.fetch_message_limited_reusing(uid, size, MAX_MESSAGE_BYTES)
            .await
            .map(|raw| {
                raw.map(|raw| FetchedBody {
                    bytes_received: raw.len() as u64,
                    raw,
                    is_partial: false,
                })
            })
    }

    pub(crate) async fn fetch_partial_message(
        &mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<FetchedBody>, ImapError> {
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        let guard = self.body_guard.clone().ok_or_else(protocol)?;
        guard.reset_budget();
        let query = timeout(
            body_timeout(size),
            fetch_bodystructure(
                self.inner.get_mut(),
                &format!("MAILXB{}", self.body_tag),
                uid,
            ),
        )
        .await
        .map_err(|_| ImapError::Timeout)?;
        match guard.check(query) {
            Ok(Some(structure)) => {
                if let Ok(Some(plan)) = partial_plan(&structure) {
                    self.body_tag = self.body_tag.wrapping_add(1).max(1);
                    guard.reset_budget();
                    let fetched = timeout(
                        body_timeout(size),
                        fetch_sections(
                            self.inner.get_mut(),
                            &format!("MAILXB{}", self.body_tag),
                            uid,
                            &plan.sections,
                            payload_limit,
                        ),
                    )
                    .await
                    .map_err(|_| ImapError::Timeout)?;
                    let parts = match guard.check(fetched) {
                        Ok(parts) => parts,
                        Err(ImapError::Rejected) => None,
                        Err(error) => return Err(error),
                    };
                    if let Some(parts) = parts
                        && let Ok(raw) = synthesize_partial(&plan, &parts)
                    {
                        let bytes_received = parts.values().map(|part| part.len() as u64).sum();
                        return Ok(Some(FetchedBody {
                            raw,
                            is_partial: true,
                            bytes_received,
                        }));
                    }
                }
            }
            Ok(None) => {}
            Err(ImapError::Rejected) => {}
            Err(error) => return Err(error),
        }
        Ok(None)
    }

    pub(crate) async fn fetch_message_limited_reusing(
        &mut self,
        uid: u32,
        size: Option<u64>,
        payload_limit: usize,
    ) -> Result<Option<Vec<u8>>, ImapError> {
        if uid == 0 {
            return Err(protocol());
        }
        let payload_limit = payload_limit.min(MAX_MESSAGE_BYTES);
        if payload_limit == 0 || size.is_some_and(|value| value > payload_limit as u64) {
            return Err(ImapError::TooLarge);
        }
        let guard = self.body_guard.clone().ok_or_else(protocol)?;
        self.body_tag = self.body_tag.wrapping_add(1).max(1);
        let tag = format!("MAILXB{}", self.body_tag);
        guard.reset_budget();
        let result = timeout(
            body_timeout(size),
            fetch(
                self.inner.get_mut(),
                &tag,
                uid,
                Limits {
                    payload: payload_limit,
                    ..Limits::default()
                },
            ),
        )
        .await
        .map_err(|_| ImapError::Timeout)?;
        guard.check(result)
    }
}

pub(crate) struct FetchedBody {
    pub raw: Vec<u8>,
    pub is_partial: bool,
    pub bytes_received: u64,
}

fn body_timeout(size: Option<u64>) -> Duration {
    size.map(|size| Duration::from_secs(size.div_ceil(64 * 1024)))
        .unwrap_or(MAX_BODY_TIMEOUT)
        .clamp(COMMAND_TIMEOUT, MAX_BODY_TIMEOUT)
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub(super) payload: usize,
    pub(super) control: usize,
    pub(super) line: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            payload: MAX_MESSAGE_BYTES,
            control: MAX_CONTROL_BYTES,
            line: MAX_LINE_BYTES,
        }
    }
}

#[derive(Default)]
pub(super) struct Budget {
    declared: usize,
    received: usize,
    control: usize,
}

async fn fetch<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    limits: Limits,
) -> Result<Option<Vec<u8>>, ImapError> {
    let command = format!("{tag} UID FETCH {uid} (UID BODY.PEEK[])\r\n");
    stream
        .write_all(command.as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut body = None;
    loop {
        let mut raw = read_response(&mut reader, &mut budget, limits).await?;
        match classify_response(&raw, tag, uid)? {
            Reply::Body { range, quoted } => {
                if body.is_some() {
                    return Err(protocol());
                }
                if range.len() > limits.payload {
                    return Err(ImapError::TooLarge);
                }
                // The parser borrows literals from raw. Reuse that allocation
                // rather than retaining both the full response and a body copy.
                let length = range.len();
                raw.copy_within(range, 0);
                raw.truncate(length);
                if quoted {
                    unescape_quoted(&mut raw);
                }
                body = Some(raw);
            }
            Reply::Complete => return Ok(body),
            Reply::Unsolicited => {}
        }
    }
}

async fn fetch_bodystructure<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
) -> Result<Option<String>, ImapError> {
    stream
        .write_all(format!("{tag} UID FETCH {uid} (UID BODYSTRUCTURE)\r\n").as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut structure = None;
    loop {
        let raw = read_response(&mut reader, &mut budget, Limits::default()).await?;
        if let Some(value) = bodystructure_response(&raw, uid)? {
            structure = Some(value);
        }
        if let Some(status) = tagged_status(&raw, tag) {
            return match status {
                Status::Ok => Ok(structure),
                Status::No | Status::Bad => Err(ImapError::Rejected),
                _ => Err(protocol()),
            };
        }
    }
}

fn tagged_status(raw: &[u8], tag: &str) -> Option<Status> {
    let line = std::str::from_utf8(raw).ok()?;
    let mut fields = line.split_ascii_whitespace();
    (fields.next()? == tag).then_some(())?;
    match fields.next()?.to_ascii_uppercase().as_str() {
        "OK" => Some(Status::Ok),
        "NO" => Some(Status::No),
        "BAD" => Some(Status::Bad),
        _ => None,
    }
}

fn bodystructure_response(raw: &[u8], uid: u32) -> Result<Option<String>, ImapError> {
    let text = std::str::from_utf8(raw).map_err(|_| protocol())?;
    if !text.starts_with('*') || find_ascii_case_insensitive(raw, b" FETCH (").is_none() {
        return Ok(None);
    }
    let uid_token = format!("UID {uid}");
    let Some(uid_index) = find_ascii_case_insensitive(raw, uid_token.as_bytes()) else {
        return Ok(None);
    };
    if !raw
        .get(uid_index + uid_token.len())
        .is_some_and(u8::is_ascii_whitespace)
    {
        return Ok(None);
    }
    let Some(start) = find_ascii_case_insensitive(raw, b"BODYSTRUCTURE") else {
        return Ok(None);
    };
    let structure_start = raw[start + "BODYSTRUCTURE".len()..]
        .iter()
        .position(|byte| *byte == b'(')
        .map(|index| start + "BODYSTRUCTURE".len() + index)
        .ok_or_else(protocol)?;
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().copied().enumerate().skip(structure_start) {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'(' => {
                depth += 1;
                if depth > MAX_NESTING {
                    return Err(protocol());
                }
            }
            b')' => {
                depth = depth.checked_sub(1).ok_or_else(protocol)?;
                if depth == 0 {
                    return Ok(Some(text[structure_start..=index].to_owned()));
                }
            }
            _ => {}
        }
    }
    Err(protocol())
}

fn find_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

async fn fetch_sections<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    tag: &str,
    uid: u32,
    sections: &[String],
    payload_limit: usize,
) -> Result<Option<HashMap<String, Vec<u8>>>, ImapError> {
    let requested = sections
        .iter()
        .map(|section| format!("BODY.PEEK[{section}]"))
        .collect::<Vec<_>>()
        .join(" ");
    stream
        .write_all(format!("{tag} UID FETCH {uid} (UID {requested})\r\n").as_bytes())
        .await
        .map_err(|_| network())?;
    stream.flush().await.map_err(|_| network())?;
    let mut reader = BufReader::with_capacity(READ_CHUNK, stream);
    let mut budget = Budget::default();
    let mut bodies = HashMap::new();
    let limits = Limits {
        payload: payload_limit,
        ..Limits::default()
    };
    loop {
        let raw = read_response(&mut reader, &mut budget, limits).await?;
        match classify_sections(&raw, tag, uid)? {
            SectionReply::Bodies(values) => {
                for (section, range, quoted) in values {
                    if !sections.contains(&section) || bodies.contains_key(&section) {
                        return Err(protocol());
                    }
                    let mut value = raw[range].to_vec();
                    if quoted {
                        unescape_quoted(&mut value);
                    }
                    bodies.insert(section, value);
                }
            }
            SectionReply::Complete => {
                if sections.iter().any(|section| !bodies.contains_key(section)) {
                    return Err(protocol());
                }
                return Ok(Some(bodies));
            }
            SectionReply::Unsolicited => {}
        }
    }
}

enum SectionReply {
    Bodies(Vec<(String, Range<usize>, bool)>),
    Complete,
    Unsolicited,
}

#[derive(Clone)]
enum Sexp {
    List(Vec<Sexp>),
    Text(String),
    Nil,
}

#[derive(Clone)]
enum MimeNode {
    Multipart {
        subtype: String,
        boundary: String,
        children: Vec<MimeNode>,
    },
    Leaf {
        section: String,
        headers: String,
        deferred_size: Option<u64>,
    },
}

struct PartialPlan {
    root: MimeNode,
    sections: Vec<String>,
}

fn partial_plan(raw: &str) -> Result<Option<PartialPlan>, ImapError> {
    if raw.len() > MAX_CONTROL_BYTES {
        return Err(ImapError::TooLarge);
    }
    let bytes = raw.as_bytes();
    let mut cursor = 0;
    let value = parse_sexp(bytes, &mut cursor, 0)?;
    skip_space(bytes, &mut cursor);
    if cursor != bytes.len() {
        return Ok(None);
    }
    let mut sections = vec!["HEADER".to_owned()];
    let mut deferred_total = 0u64;
    let root = match parse_mime_node(&value, String::new(), &mut sections, &mut deferred_total) {
        Ok(root) => root,
        Err(_) => return Ok(None),
    };
    if deferred_total < 64 * 1024 {
        return Ok(None);
    }
    Ok(Some(PartialPlan { root, sections }))
}

fn parse_mime_node(
    value: &Sexp,
    prefix: String,
    sections: &mut Vec<String>,
    deferred_total: &mut u64,
) -> Result<MimeNode, ImapError> {
    let Sexp::List(values) = value else {
        return Err(protocol());
    };
    if values
        .first()
        .is_some_and(|value| matches!(value, Sexp::List(_)))
    {
        let mut children = Vec::new();
        let mut index = 0;
        while values
            .get(index)
            .is_some_and(|value| matches!(value, Sexp::List(_)))
        {
            let section = if prefix.is_empty() {
                (children.len() + 1).to_string()
            } else {
                format!("{prefix}.{}", children.len() + 1)
            };
            children.push(parse_mime_node(
                &values[index],
                section,
                sections,
                deferred_total,
            )?);
            index += 1;
        }
        let subtype = text(values.get(index).ok_or_else(protocol)?)?.to_ascii_lowercase();
        let boundary = parse_params(values.get(index + 1))
            .into_iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("BOUNDARY"))
            .map(|(_, value)| value)
            .ok_or_else(protocol)?;
        return Ok(MimeNode::Multipart {
            subtype,
            boundary,
            children,
        });
    }
    let kind = text(values.first().ok_or_else(protocol)?)?.to_ascii_lowercase();
    let subtype = text(values.get(1).ok_or_else(protocol)?)?.to_ascii_lowercase();
    if kind == "message" && matches!(subtype.as_str(), "rfc822" | "global") {
        return Err(protocol());
    }
    let section = if prefix.is_empty() {
        "1".to_owned()
    } else {
        prefix
    };
    let params = parse_params(values.get(2));
    let content_id = optional_text(values.get(3));
    let encoding = optional_text(values.get(5)).unwrap_or_else(|| "7bit".to_owned());
    let octets = optional_text(values.get(6))
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(protocol)?;
    let ext_start = if kind == "text" { 8 } else { 7 };
    let mut disposition = values.iter().skip(ext_start).find_map(|value| {
        let Sexp::List(items) = value else {
            return None;
        };
        let name = optional_text(items.first())?;
        matches!(name.to_ascii_uppercase().as_str(), "INLINE" | "ATTACHMENT")
            .then(|| (name, parse_params(items.get(1))))
    });
    let disposition_name = disposition
        .as_ref()
        .map(|(name, _)| name.to_ascii_uppercase());
    let inline = disposition_name.as_deref() == Some("INLINE") || content_id.is_some();
    let attachment = disposition_name.as_deref() == Some("ATTACHMENT");
    let defer = !inline && (attachment || kind != "text") && octets >= 16 * 1024;
    if defer && disposition.is_none() {
        let filename = params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("NAME"))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| "attachment".to_owned());
        disposition = Some((
            "ATTACHMENT".to_owned(),
            vec![("FILENAME".to_owned(), filename)],
        ));
    }
    let deferred_size = defer.then(|| {
        if encoding.eq_ignore_ascii_case("base64") {
            octets.saturating_mul(3) / 4
        } else {
            octets
        }
    });
    if deferred_size.is_some() {
        *deferred_total = deferred_total.saturating_add(octets);
    } else {
        sections.push(section.clone());
    }
    let mut content_type = format!("{kind}/{subtype}");
    for (key, value) in params {
        content_type.push_str(&format!(
            "; {}=\"{}\"",
            key.to_ascii_lowercase(),
            quote_value(&value)
        ));
    }
    let mut headers = format!("Content-Type: {content_type}");
    if let Some(id) = content_id {
        headers.push_str(&format!("\r\nContent-ID: {id}"));
    }
    headers.push_str(&format!("\r\nContent-Transfer-Encoding: {encoding}"));
    if let Some((name, params)) = disposition {
        headers.push_str(&format!(
            "\r\nContent-Disposition: {}",
            name.to_ascii_lowercase()
        ));
        for (key, value) in params {
            headers.push_str(&format!(
                "; {}=\"{}\"",
                key.to_ascii_lowercase(),
                quote_value(&value)
            ));
        }
    }
    if let Some(size) = deferred_size {
        headers.push_str(&format!("\r\nX-MailX-Deferred-Attachment: {size}"));
    }
    Ok(MimeNode::Leaf {
        section,
        headers,
        deferred_size,
    })
}

fn parse_params(value: Option<&Sexp>) -> Vec<(String, String)> {
    let Some(Sexp::List(items)) = value else {
        return Vec::new();
    };
    items
        .chunks(2)
        .filter_map(|pair| Some((optional_text(pair.first())?, optional_text(pair.get(1))?)))
        .collect()
}

fn optional_text(value: Option<&Sexp>) -> Option<String> {
    match value? {
        Sexp::Text(value) => Some(value.clone()),
        Sexp::Nil | Sexp::List(_) => None,
    }
}

fn text(value: &Sexp) -> Result<String, ImapError> {
    match value {
        Sexp::Text(value) => Ok(value.clone()),
        _ => Err(protocol()),
    }
}

fn quote_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

fn skip_space(bytes: &[u8], cursor: &mut usize) {
    while bytes.get(*cursor).is_some_and(u8::is_ascii_whitespace) {
        *cursor += 1;
    }
}

fn parse_sexp(bytes: &[u8], cursor: &mut usize, depth: usize) -> Result<Sexp, ImapError> {
    skip_space(bytes, cursor);
    if depth > MAX_NESTING {
        return Err(protocol());
    }
    match bytes.get(*cursor).copied().ok_or_else(protocol)? {
        b'(' => {
            *cursor += 1;
            let mut values = Vec::new();
            loop {
                skip_space(bytes, cursor);
                if bytes.get(*cursor) == Some(&b')') {
                    *cursor += 1;
                    return Ok(Sexp::List(values));
                }
                values.push(parse_sexp(bytes, cursor, depth + 1)?);
            }
        }
        b')' => Err(protocol()),
        b'"' => {
            *cursor += 1;
            let mut value = Vec::new();
            loop {
                let byte = *bytes.get(*cursor).ok_or_else(protocol)?;
                *cursor += 1;
                match byte {
                    b'\\' => {
                        value.push(*bytes.get(*cursor).ok_or_else(protocol)?);
                        *cursor += 1;
                    }
                    b'"' => break,
                    _ => value.push(byte),
                }
            }
            Ok(Sexp::Text(
                String::from_utf8(value).map_err(|_| protocol())?,
            ))
        }
        _ => {
            let start = *cursor;
            while bytes
                .get(*cursor)
                .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b')')
            {
                *cursor += 1;
            }
            if *cursor == start {
                return Err(protocol());
            }
            let value = std::str::from_utf8(&bytes[start..*cursor]).map_err(|_| protocol())?;
            if value.eq_ignore_ascii_case("NIL") {
                Ok(Sexp::Nil)
            } else {
                Ok(Sexp::Text(value.to_owned()))
            }
        }
    }
}

fn classify_sections(raw: &[u8], tag: &str, uid: u32) -> Result<SectionReply, ImapError> {
    let (remaining, response) = Response::parse(raw).map_err(|_| protocol())?;
    if !remaining.is_empty() {
        return Err(protocol());
    }
    if super::policy::response(&response) {
        return Err(ImapError::ProviderPolicy);
    }
    match response {
        Response::Done {
            tag: response_tag,
            status,
            ..
        } if response_tag.as_bytes() == tag.as_bytes() => match status {
            Status::Ok => Ok(SectionReply::Complete),
            Status::No | Status::Bad => Err(ImapError::Rejected),
            _ => Err(protocol()),
        },
        Response::Fetch(_, attributes) => {
            let mut found_uid = false;
            let mut bodies = Vec::new();
            for attribute in attributes {
                match attribute {
                    AttributeValue::Uid(value) => {
                        if found_uid || value != uid {
                            return Err(protocol());
                        }
                        found_uid = true;
                    }
                    AttributeValue::BodySection {
                        section,
                        index: None,
                        data: Some(data),
                    } => {
                        let key = match section {
                            Some(SectionPath::Full(MessageSection::Header)) => "HEADER".to_owned(),
                            Some(SectionPath::Part(path, None)) => path
                                .iter()
                                .map(u32::to_string)
                                .collect::<Vec<_>>()
                                .join("."),
                            _ => return Err(protocol()),
                        };
                        let start = (data.as_ptr() as usize)
                            .checked_sub(raw.as_ptr() as usize)
                            .ok_or_else(protocol)?;
                        let end = start.checked_add(data.len()).ok_or_else(protocol)?;
                        if end > raw.len() {
                            return Err(protocol());
                        }
                        bodies.push((key, start..end, start > 0 && raw[start - 1] == b'"'));
                    }
                    AttributeValue::BodySection { .. }
                    | AttributeValue::Rfc822(_)
                    | AttributeValue::Rfc822Header(_)
                    | AttributeValue::Rfc822Text(_) => return Err(protocol()),
                    _ => {}
                }
            }
            if !found_uid {
                return Err(protocol());
            }
            Ok(SectionReply::Bodies(bodies))
        }
        _ => Ok(SectionReply::Unsolicited),
    }
}

fn synthesize_partial(
    plan: &PartialPlan,
    parts: &HashMap<String, Vec<u8>>,
) -> Result<Vec<u8>, ImapError> {
    let header = parts.get("HEADER").ok_or_else(protocol)?;
    if !header
        .windows(13)
        .any(|window| window.eq_ignore_ascii_case(b"Content-Type:"))
        || !header.ends_with(b"\r\n\r\n")
    {
        return Err(protocol());
    }
    let mut raw = header.clone();
    match &plan.root {
        MimeNode::Multipart { boundary, .. } => {
            let delimiter = format!("--{boundary}\r\n");
            synthesize_children(&mut raw, &plan.root, parts, &delimiter)?;
            raw.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        }
        MimeNode::Leaf {
            section,
            deferred_size,
            ..
        } => {
            if let Some(size) = deferred_size {
                raw.truncate(raw.len() - 2);
                raw.extend_from_slice(
                    format!("X-MailX-Deferred-Attachment: {size}\r\n\r\n").as_bytes(),
                );
            } else {
                raw.extend_from_slice(parts.get(section).ok_or_else(protocol)?);
            }
        }
    }
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(ImapError::TooLarge);
    }
    Ok(raw)
}

fn synthesize_children(
    output: &mut Vec<u8>,
    node: &MimeNode,
    parts: &HashMap<String, Vec<u8>>,
    delimiter: &str,
) -> Result<(), ImapError> {
    let MimeNode::Multipart { children, .. } = node else {
        return Err(protocol());
    };
    for child in children {
        output.extend_from_slice(delimiter.as_bytes());
        match child {
            MimeNode::Multipart {
                subtype, boundary, ..
            } => {
                output.extend_from_slice(
                    format!(
                        "Content-Type: multipart/{subtype}; boundary=\"{}\"\r\n\r\n",
                        quote_value(boundary)
                    )
                    .as_bytes(),
                );
                let child_delimiter = format!("--{boundary}\r\n");
                synthesize_children(output, child, parts, &child_delimiter)?;
                output.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            }
            MimeNode::Leaf {
                section,
                headers,
                deferred_size,
            } => {
                output.extend_from_slice(format!("{headers}\r\n\r\n").as_bytes());
                if deferred_size.is_none() {
                    output.extend_from_slice(parts.get(section).ok_or_else(protocol)?);
                }
                output.extend_from_slice(b"\r\n");
            }
        }
        if output.len() > MAX_MESSAGE_BYTES {
            return Err(ImapError::TooLarge);
        }
    }
    Ok(())
}

pub(super) async fn read_response<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    budget: &mut Budget,
    limits: Limits,
) -> Result<Vec<u8>, ImapError> {
    let mut raw = Vec::new();
    let mut nesting = 0;
    loop {
        let line = read_line(reader, budget, limits).await?;
        let literal = literal_length(&line, &mut nesting)?;
        append(&mut raw, &line, limits)?;
        let Some(length) = literal else {
            return Ok(raw);
        };
        // Validate the declaration before reserving or reading its payload.
        budget.declared = budget
            .declared
            .checked_add(length)
            .filter(|value| *value <= limits.payload)
            .ok_or(ImapError::TooLarge)?;
        let mut remaining = length;
        let mut chunk = [0; READ_CHUNK];
        while remaining > 0 {
            let requested = remaining.min(chunk.len());
            let received = reader
                .read(&mut chunk[..requested])
                .await
                .map_err(|_| network())?;
            if received == 0 {
                return Err(protocol());
            }
            budget.received = budget
                .received
                .checked_add(received)
                .filter(|value| *value <= limits.payload)
                .ok_or(ImapError::TooLarge)?;
            append(&mut raw, &chunk[..received], limits)?;
            remaining -= received;
        }
    }
}

async fn read_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    budget: &mut Budget,
    limits: Limits,
) -> Result<Vec<u8>, ImapError> {
    let mut line = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| network())?;
        if available.is_empty() {
            return Err(protocol());
        }
        let length = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |offset| offset + 1);
        let complete = available[length - 1] == b'\n';
        if line.len().saturating_add(length) > limits.line {
            return Err(protocol());
        }
        budget.control = budget
            .control
            .checked_add(length)
            .filter(|value| *value <= limits.control)
            .ok_or_else(protocol)?;
        line.extend_from_slice(&available[..length]);
        reader.consume(length);
        if complete {
            if !line.ends_with(b"\r\n") {
                return Err(protocol());
            }
            return Ok(line);
        }
    }
}

/// Bound parser nesting and identify a literal only outside quoted strings.
/// Literal bytes themselves never pass through this syntax scan.
fn literal_length(line: &[u8], nesting: &mut usize) -> Result<Option<usize>, ImapError> {
    let mut quoted = false;
    let mut escaped = false;
    let mut marker = None;
    for (index, byte) in line[..line.len() - 2].iter().copied().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'(' => {
                    *nesting += 1;
                    if *nesting > MAX_NESTING {
                        return Err(protocol());
                    }
                }
                b')' => *nesting = nesting.saturating_sub(1),
                b'{' => marker = Some(index),
                _ => {}
            }
        }
    }
    if quoted {
        return Err(protocol());
    }
    let Some(marker) = marker.filter(|_| line.ends_with(b"}\r\n")) else {
        return Ok(None);
    };
    // Status response text can contain braces without declaring a literal.
    // Other responses (for example LIST mailbox names) may have a literal
    // outside parentheses, so nesting alone must never exempt a declaration.
    if *nesting == 0
        && matches!(
            Response::parse(line),
            Ok((
                [],
                Response::Done { .. } | Response::Data { .. } | Response::Continue(_)
            ))
        )
    {
        return Ok(None);
    }
    let digits = &line[marker + 1..line.len() - 3];
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(protocol());
    }
    digits
        .iter()
        .try_fold(0usize, |number, digit| {
            number
                .checked_mul(10)
                .and_then(|number| number.checked_add(usize::from(*digit - b'0')))
                .ok_or(ImapError::TooLarge)
        })
        .map(Some)
}

fn append(raw: &mut Vec<u8>, bytes: &[u8], limits: Limits) -> Result<(), ImapError> {
    let maximum = limits.payload.saturating_add(limits.control);
    let needed = raw
        .len()
        .checked_add(bytes.len())
        .filter(|needed| *needed <= maximum)
        .ok_or(ImapError::TooLarge)?;
    if needed > raw.capacity() {
        let capacity = needed.max(raw.capacity().saturating_mul(2)).min(maximum);
        raw.try_reserve_exact(capacity - raw.len())
            .map_err(|_| protocol())?;
    }
    raw.extend_from_slice(bytes);
    Ok(())
}

enum Reply {
    Body { range: Range<usize>, quoted: bool },
    Complete,
    Unsolicited,
}

fn classify_response(raw: &[u8], tag: &str, uid: u32) -> Result<Reply, ImapError> {
    let (remaining, response) = Response::parse(raw).map_err(|_| protocol())?;
    if !remaining.is_empty() {
        return Err(protocol());
    }
    if super::policy::response(&response) {
        return Err(ImapError::ProviderPolicy);
    }
    match response {
        Response::Done {
            tag: response_tag,
            status,
            ..
        } if response_tag.as_bytes() == tag.as_bytes() => match status {
            Status::Ok => Ok(Reply::Complete),
            Status::No | Status::Bad => Err(ImapError::Rejected),
            _ => Err(protocol()),
        },
        Response::Done { .. }
        | Response::Continue(_)
        | Response::Data {
            status: Status::Bye,
            ..
        } => Err(protocol()),
        Response::Fetch(_, attributes) => {
            let mut found_uid = None;
            let mut body = None;
            for attribute in &attributes {
                match attribute {
                    AttributeValue::Uid(value) => {
                        if found_uid.replace(*value).is_some() || *value != uid {
                            return Err(protocol());
                        }
                    }
                    AttributeValue::BodySection {
                        section: None,
                        index: None,
                        data: Some(value),
                    } if body.is_none() => body = Some(value.as_ref()),
                    AttributeValue::BodySection { .. }
                    | AttributeValue::Rfc822(_)
                    | AttributeValue::Rfc822Header(_)
                    | AttributeValue::Rfc822Text(_) => return Err(protocol()),
                    _ => {}
                }
            }
            let body = body
                .filter(|_| found_uid == Some(uid))
                .ok_or_else(protocol)?;
            if body.is_empty() {
                // The dependency uses a static empty slice for BODY[] "".
                return Ok(Reply::Body {
                    range: 0..0,
                    quoted: false,
                });
            }
            let start = (body.as_ptr() as usize)
                .checked_sub(raw.as_ptr() as usize)
                .ok_or_else(protocol)?;
            let end = start.checked_add(body.len()).ok_or_else(protocol)?;
            if end > raw.len() {
                return Err(protocol());
            }
            Ok(Reply::Body {
                range: start..end,
                quoted: start > 0 && raw[start - 1] == b'"',
            })
        }
        _ => Ok(Reply::Unsolicited),
    }
}

pub(super) fn unescape_quoted(bytes: &mut Vec<u8>) {
    // imap-proto preserves quoted-string backslashes in its borrowed slice.
    // Its parser has already validated that each escape is a quote/backslash.
    let mut read = 0;
    let mut write = 0;
    while read < bytes.len() {
        if bytes[read] == b'\\' {
            read += 1;
        }
        bytes[write] = bytes[read];
        write += 1;
        read += 1;
    }
    bytes.truncate(write);
}

pub(super) fn protocol() -> ImapError {
    ImapError::Protocol("invalid or incomplete message response".into())
}

pub(super) fn network() -> ImapError {
    ImapError::Net(crate::net::NetError::Connect(
        "message transfer failed".into(),
    ))
}

#[cfg(test)]
mod tests;
