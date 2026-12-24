//! Outgoing MIME construction (docs/architecture/sending.md §8).
//!
//! A pure function from the draft content and a few generated values to the
//! exact bytes that will be sent, plus the SMTP envelope. `lettre` only builds
//! and encodes the message; nothing here touches the network.
//!
//! Address policy: step 1's conservative local validator
//! (`drafts::validate::valid_address`: ASCII dot-atom local part, ASCII host,
//! no quoted or internationalized forms) stays authoritative because it is
//! stricter than lettre's parser (lettre accepts quoted local parts and IDNA
//! domains). The builder additionally requires lettre to accept the address,
//! so both agree before a byte is produced.

use std::str::FromStr;

use sha2::Digest;

use chrono::{DateTime, FixedOffset, Local, Utc};
use lettre::address::Envelope;
use lettre::message::header::{ContentType, HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart, SinglePart};
use lettre::{Address, Message};
use uuid::Uuid;

use super::attachment::{AttachmentData, InlineImageData, inline_part, part};
use crate::AppError;
use crate::drafts::body::{email_document, referenced_cids};
use crate::drafts::types::Draft;
use crate::drafts::validate::valid_address;
use crate::mail::MailAddress;

/// SMTP envelope: `MAIL FROM` and the deduplicated `RCPT TO` list.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SmtpEnvelope {
    pub from: String,
    /// Display name frozen with the From header for local Sent summaries.
    #[serde(default, rename = "fromName", skip_serializing_if = "Option::is_none")]
    pub from_name: Option<String>,
    /// Records how the sender was selected, even after the alias is deleted.
    #[serde(default, rename = "fromWildcard")]
    pub from_wildcard: bool,
    pub recipients: Vec<String>,
    /// Automatic blind copies follow this prefix. Older envelopes contain only explicit recipients.
    #[serde(
        default,
        rename = "explicitRecipientCount",
        skip_serializing_if = "Option::is_none"
    )]
    pub explicit_recipient_count: Option<usize>,
}

impl SmtpEnvelope {
    pub(crate) fn add_auto_bcc(&mut self, bcc: &[String]) -> Result<(), AppError> {
        let explicit_count = self.recipients.len();
        for address in bcc {
            let address = checked_address(address, "identity.bcc")?;
            if !self
                .recipients
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(address.as_ref()))
            {
                self.explicit_recipient_count.get_or_insert(explicit_count);
                self.recipients.push(address.to_string());
            }
        }
        Ok(())
    }
}

/// What is persisted at enqueue time and sent unchanged on every attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BuiltMessage {
    pub mime: Vec<u8>,
    pub envelope: SmtpEnvelope,
    /// With angle brackets, as written in the header.
    pub message_id: String,
}

pub(crate) struct OutgoingMessage<'a> {
    pub sender_address: &'a str,
    pub sender_name: Option<&'a str>,
    /// Written as `Reply-To` when set (the sending address's reply address).
    pub reply_to: Option<&'a str>,
    pub draft: &'a Draft,
    /// With angle brackets; see [`new_message_id`].
    pub message_id: &'a str,
    pub date: DateTime<FixedOffset>,
    /// Files to attach; empty keeps the plain `multipart/alternative` layout.
    pub attachments: &'a [AttachmentData],
    /// Inline pictures; only those the HTML references are sent, once each and
    /// in order of first appearance. Empty keeps the layout without `related`.
    pub inline_images: &'a [InlineImageData],
}

/// `<uuid@domain-of-the-sender-address>`.
pub(crate) fn new_message_id(sender_address: &str) -> Result<String, AppError> {
    let address = checked_address(sender_address, "account.emailAddress")?;
    Ok(format!("<{}@{}>", Uuid::new_v4(), address.domain()))
}

/// Message-ID for the server-side copy of a local draft: an opaque digest of
/// the draft id and revision at the sender's domain. It is stable across
/// retries of the same revision (so a lost APPEND answer cannot duplicate the
/// copy), uses a real domain instead of a reserved TLD, and exposes neither
/// the draft's UUID nor how often it was edited.
pub(crate) fn mirror_message_id(
    sender_address: &str,
    draft_id: &str,
    revision: u32,
) -> Result<String, AppError> {
    let address = checked_address(sender_address, "account.emailAddress")?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"mailx-draft-mirror:");
    hasher.update(draft_id.as_bytes());
    hasher.update(b":");
    hasher.update(revision.to_le_bytes());
    let digest = hasher.finalize();
    let token: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("<{token}@{}>", address.domain()))
}

/// A Content-ID for an inline image, without angle brackets: 32 lowercase hex
/// digits at the sender's domain. `drafts::body::cid_of` accepts this shape only.
pub(crate) fn new_content_id(sender_address: &str) -> Result<String, AppError> {
    let address = checked_address(sender_address, "account.emailAddress")?;
    Ok(format!("{}@{}", Uuid::new_v4().simple(), address.domain()))
}

/// Converts a UTC timestamp into the machine's local offset at that instant for the `Date` header.
pub(crate) fn local_at(utc: DateTime<Utc>) -> DateTime<FixedOffset> {
    utc.with_timezone(&Local).fixed_offset()
}

/// The current time in the machine's local offset, for the `Date` header.
#[cfg(test)]
pub(crate) fn local_now() -> DateTime<FixedOffset> {
    local_at(Utc::now())
}

/// Replaces the top-level `Date` header in a built MIME message while leaving
/// every other header and the entire body untouched.
pub(crate) fn replace_date_header(mime: &[u8], date: DateTime<FixedOffset>) -> Vec<u8> {
    let (header_end, line_ending): (usize, &[u8]) =
        if let Some(pos) = mime.windows(4).position(|window| window == b"\r\n\r\n") {
            (pos + 2, b"\r\n")
        } else if let Some(pos) = mime.windows(2).position(|window| window == b"\n\n") {
            (pos + 1, b"\n")
        } else {
            return mime.to_vec();
        };
    let headers = &mime[..header_end];
    let rest = &mime[header_end..];
    let replacement = format!("Date: {}", date.to_rfc2822());
    let mut out = Vec::with_capacity(mime.len() + 64);
    let mut index = 0;
    let mut replaced = false;
    while index < headers.len() {
        let end = headers[index..]
            .windows(line_ending.len())
            .position(|window| window == line_ending)
            .map(|offset| index + offset + line_ending.len())
            .unwrap_or(headers.len());
        let line = &headers[index..end];
        let is_date = line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"date:");
        if is_date {
            if !replaced {
                out.extend_from_slice(replacement.as_bytes());
                out.extend_from_slice(line_ending);
                replaced = true;
            }
            index = end;
            // Skip any folded continuation lines belonging to the replaced Date header.
            while index < headers.len() && matches!(headers[index], b' ' | b'\t') {
                index = headers[index..]
                    .windows(line_ending.len())
                    .position(|window| window == line_ending)
                    .map(|offset| index + offset + line_ending.len())
                    .unwrap_or(headers.len());
            }
        } else {
            out.extend_from_slice(line);
            index = end;
        }
    }
    if !replaced {
        out.extend_from_slice(replacement.as_bytes());
        out.extend_from_slice(line_ending);
    }
    out.extend_from_slice(rest);
    out
}

fn plain(value: &str) -> bool {
    !value.chars().any(char::is_control)
}

fn checked_address(address: &str, field: &str) -> Result<Address, AppError> {
    if !valid_address(address) {
        return Err(AppError::validation(field));
    }
    Address::from_str(address).map_err(|_| AppError::validation(field))
}

fn mailbox(entry: &MailAddress, field: &str) -> Result<Mailbox, AppError> {
    let name = entry
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if name.is_some_and(|name| !plain(name)) {
        return Err(AppError::validation(field));
    }
    let address = checked_address(entry.address.trim(), field)?;
    Ok(Mailbox::new(name.map(str::to_owned), address))
}

/// One `<local@domain>` token: printable ASCII, no spaces, no nested brackets.
fn message_id_token(token: &str) -> bool {
    let Some(inner) = token
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
    else {
        return false;
    };
    inner.len() <= 998
        && inner.contains('@')
        && inner
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'<' && b != b'>')
}

fn message_id_list(value: &str, field: &str) -> Result<(), AppError> {
    let mut tokens = value.split(' ').peekable();
    tokens.peek().ok_or_else(|| AppError::validation(field))?;
    if tokens.all(message_id_token) {
        Ok(())
    } else {
        Err(AppError::validation(field))
    }
}

pub(crate) fn build(message: &OutgoingMessage<'_>) -> Result<BuiltMessage, AppError> {
    build_inner(message, false)
}

/// Like [`build`], but keeps the `Bcc:` header. A sent message never carries
/// one (Bcc recipients live only in the envelope); a mirrored draft stored in
/// the server Drafts folder does, so other clients show the Bcc line.
pub(crate) fn build_for_draft(message: &OutgoingMessage<'_>) -> Result<BuiltMessage, AppError> {
    build_inner(message, true)
}

fn build_inner(message: &OutgoingMessage<'_>, include_bcc: bool) -> Result<BuiltMessage, AppError> {
    let draft = message.draft;
    let sender_address = checked_address(message.sender_address, "account.emailAddress")?;
    let sender_name = message
        .sender_name
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if sender_name.is_some_and(|name| !plain(name)) {
        return Err(AppError::validation("account.senderName"));
    }
    let reply_to = message
        .reply_to
        .map(|address| checked_address(address.trim(), "identity.replyTo"))
        .transpose()?;
    if !message_id_token(message.message_id) {
        return Err(AppError::validation("messageId"));
    }
    if !plain(&draft.subject) {
        return Err(AppError::validation("draft.subject"));
    }
    if let Some(value) = &draft.in_reply_to {
        message_id_list(value, "draft.inReplyTo")?;
    }
    if let Some(value) = &draft.references {
        message_id_list(value, "draft.references")?;
    }

    let to = draft
        .to
        .iter()
        .map(|entry| mailbox(entry, "draft.to"))
        .collect::<Result<Vec<_>, _>>()?;
    let cc = draft
        .cc
        .iter()
        .map(|entry| mailbox(entry, "draft.cc"))
        .collect::<Result<Vec<_>, _>>()?;
    let bcc = draft
        .bcc
        .iter()
        .map(|entry| mailbox(entry, "draft.bcc"))
        .collect::<Result<Vec<_>, _>>()?;

    // To + Cc + Bcc, case-insensitively deduplicated, first spelling kept.
    let mut recipients: Vec<Address> = Vec::new();
    for entry in to.iter().chain(&cc).chain(&bcc) {
        let known = recipients
            .iter()
            .any(|seen| seen.to_string().eq_ignore_ascii_case(entry.email.as_ref()));
        if !known {
            recipients.push(entry.email.clone());
        }
    }
    if recipients.is_empty() {
        return Err(AppError::validation("draft.recipients"));
    }
    let envelope = Envelope::new(Some(sender_address.clone()), recipients)
        .map_err(|_| AppError::validation("draft.recipients"))?;

    let mut builder = Message::builder()
        .from(Mailbox::new(
            sender_name.map(str::to_owned),
            sender_address.clone(),
        ))
        .subject(draft.subject.clone())
        .message_id(Some(message.message_id.to_owned()))
        .envelope(envelope.clone());
    if let Some(address) = reply_to {
        builder = builder.reply_to(Mailbox::new(None, address));
    }
    for entry in to {
        builder = builder.to(entry);
    }
    for entry in cc {
        builder = builder.cc(entry);
    }
    // No Bcc header is ever written for a sent message: Bcc recipients exist
    // only in the envelope. A mirrored draft keeps the header for other clients.
    if include_bcc {
        // lettre drops the Bcc header unless asked to keep it.
        builder = builder.keep_bcc();
        for entry in bcc {
            builder = builder.bcc(entry);
        }
    }
    if let Some(value) = &draft.in_reply_to {
        builder = builder.in_reply_to(value.clone());
    }
    if let Some(value) = &draft.references {
        builder = builder.references(value.clone());
    }
    let html = SinglePart::builder()
        .header(ContentType::TEXT_HTML)
        .body(email_document(&draft.body_html));
    let mut images = Vec::new();
    for cid in referenced_cids(&draft.body_html) {
        if let Some(image) = message.inline_images.iter().find(|i| i.content_id == cid) {
            images.push(inline_part(image)?);
        }
    }
    let text = SinglePart::builder()
        .header(ContentType::TEXT_PLAIN)
        .body(draft.body_text.clone());
    let body = if images.is_empty() {
        MultiPart::alternative().singlepart(text).singlepart(html)
    } else {
        let mut related = MultiPart::related().singlepart(html);
        for image in images {
            related = related.singlepart(image);
        }
        MultiPart::alternative().singlepart(text).multipart(related)
    };
    let body = if message.attachments.is_empty() {
        body
    } else {
        let mut mixed = MultiPart::mixed().multipart(body);
        for attachment in message.attachments {
            mixed = mixed.singlepart(part(attachment)?);
        }
        mixed
    };
    let mut built = builder
        .multipart(body)
        .map_err(|_| AppError::validation("draft"))?;

    // lettre can only render `Date` in UTC; the local offset is set afterwards.
    let date = HeaderValue::new(
        HeaderName::new_from_ascii_str("Date"),
        message.date.to_rfc2822(),
    );
    built.headers_mut().insert_raw(date);

    Ok(BuiltMessage {
        mime: built.formatted(),
        envelope: SmtpEnvelope {
            from: sender_address.to_string(),
            from_name: sender_name.map(str::to_owned),
            from_wildcard: false,
            explicit_recipient_count: None,
            recipients: envelope.to().iter().map(ToString::to_string).collect(),
        },
        message_id: message.message_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use mail_parser::{HeaderValue as ParsedValue, MessageParser, MimeHeaders};

    use super::*;
    use crate::drafts::types::{DraftKind, DraftOrigin};

    fn who(name: Option<&str>, address: &str) -> MailAddress {
        MailAddress {
            name: name.map(str::to_owned),
            address: address.to_owned(),
        }
    }

    fn draft() -> Draft {
        Draft {
            sender_address: None,
            id: "d".into(),
            account_id: "a".into(),
            kind: DraftKind::New,
            origin: DraftOrigin::User,
            template_id: None,
            untouched_fingerprint: None,
            template_recipients: Default::default(),
            source_email_id: None,
            source_subject: None,
            thread_detached: false,
            to: vec![who(Some("李四"), "li@example.org")],
            cc: vec![],
            bcc: vec![],
            subject: "你好，世界".into(),
            body_html: "<p>正文</p><p>第二行</p><p></p>".into(),
            body_text: "正文\n第二行\n".into(),
            in_reply_to: None,
            references: None,
            created_at: String::new(),
            updated_at: String::new(),
            revision: 1,
            attachments: vec![],
        }
    }

    fn date() -> DateTime<FixedOffset> {
        FixedOffset::east_opt(8 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 10, 23, 9, 30, 0)
            .unwrap()
    }

    fn make(draft: &Draft, name: Option<&str>) -> Result<BuiltMessage, AppError> {
        let id = new_message_id("zhang@Mail.Example.com")?;
        build(&OutgoingMessage {
            sender_address: "zhang@Mail.Example.com",
            sender_name: name,
            reply_to: None,
            draft,
            message_id: &id,
            date: date(),
            attachments: &[],
            inline_images: &[],
        })
    }

    fn header_names(raw: &[u8]) -> Vec<String> {
        let text = String::from_utf8(raw.to_vec()).unwrap();
        let head = text.split("\r\n\r\n").next().unwrap();
        head.lines()
            .filter(|line| !line.starts_with(' ') && !line.starts_with('\t'))
            .map(|line| line.split(':').next().unwrap().to_ascii_lowercase())
            .collect()
    }

    #[test]
    fn headers_are_exactly_the_documented_set() {
        let built = make(&draft(), Some("张三")).unwrap();
        assert!(built.mime.is_ascii(), "headers and body are 7-bit safe");
        let mut names = header_names(&built.mime);
        names.sort();
        assert_eq!(
            names,
            [
                "content-type",
                "date",
                "from",
                "message-id",
                "mime-version",
                "subject",
                "to"
            ]
        );
        let text = String::from_utf8(built.mime.clone()).unwrap();
        assert!(text.contains("MIME-Version: 1.0\r\n"));
        assert!(text.contains("charset=utf-8"));
        assert!(text.contains("Date: Fri, 23 Oct 2026 09:30:00 +0800\r\n"));
        assert!(!text.to_ascii_lowercase().contains("x-mailer"));
        assert!(!text.to_ascii_lowercase().contains("user-agent"));
    }

    #[test]
    fn chinese_subject_and_names_round_trip() {
        let mut draft = draft();
        draft.cc = vec![who(Some("王五"), "wang@example.org")];
        let built = make(&draft, Some("张三")).unwrap();
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        assert_eq!(parsed.subject(), Some("你好，世界"));
        let from = parsed.from().unwrap().first().unwrap();
        assert_eq!(from.name(), Some("张三"));
        assert_eq!(from.address(), Some("zhang@Mail.Example.com"));
        let to = parsed.to().unwrap().first().unwrap();
        assert_eq!(
            (to.name(), to.address()),
            (Some("李四"), Some("li@example.org"))
        );
        assert_eq!(parsed.cc().unwrap().first().unwrap().name(), Some("王五"));
        assert_eq!(parsed.body_text(0).unwrap(), "正文\r\n第二行\r\n");
    }

    #[test]
    fn from_has_only_the_address_without_a_sender_name() {
        let built = make(&draft(), None).unwrap();
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        let from = parsed.from().unwrap().first().unwrap();
        assert_eq!(from.name(), None);
        assert_eq!(from.address(), Some("zhang@Mail.Example.com"));
    }

    #[test]
    fn message_id_uses_the_sender_domain_and_is_unique() {
        let first = new_message_id("zhang@Mail.Example.com").unwrap();
        let second = new_message_id("zhang@Mail.Example.com").unwrap();
        assert_ne!(first, second);
        assert!(first.starts_with('<') && first.ends_with("@Mail.Example.com>"));
        let built = make(&draft(), None).unwrap();
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        assert_eq!(
            parsed.message_id(),
            Some(built.message_id.trim_matches(['<', '>']))
        );
    }

    #[test]
    fn mirrored_draft_keeps_bcc_header_while_sent_message_never_writes_it() {
        let mut draft = draft();
        draft.bcc = vec![who(Some("秘密"), "secret@example.net")];
        let id = new_message_id("zhang@Mail.Example.com").unwrap();
        fn message<'a>(draft: &'a Draft, id: &'a str) -> OutgoingMessage<'a> {
            OutgoingMessage {
                sender_address: "zhang@Mail.Example.com",
                sender_name: None,
                reply_to: None,
                draft,
                message_id: id,
                date: date(),
                attachments: &[],
                inline_images: &[],
            }
        }
        let sent = build(&message(&draft, &id)).unwrap();
        assert!(!header_names(&sent.mime).iter().any(|name| name == "bcc"));
        let mirror = build_for_draft(&message(&draft, &id)).unwrap();
        assert!(header_names(&mirror.mime).iter().any(|name| name == "bcc"));
        let parsed = MessageParser::default().parse(&mirror.mime).unwrap();
        let bcc = parsed.bcc().unwrap().first().unwrap();
        assert_eq!(
            (bcc.name(), bcc.address()),
            (Some("秘密"), Some("secret@example.net"))
        );
        // A draft with only Bcc recipients is still a valid message.
        draft.to.clear();
        let only_bcc = build_for_draft(&message(&draft, &id)).unwrap();
        assert!(
            header_names(&only_bcc.mime)
                .iter()
                .any(|name| name == "bcc")
        );
    }

    #[test]
    fn mirror_message_id_is_opaque_stable_and_at_the_sender_domain() {
        let draft_id = "00000000-0000-4000-8000-000000000001";
        let first = mirror_message_id("zhang@Mail.Example.com", draft_id, 1).unwrap();
        let again = mirror_message_id("zhang@Mail.Example.com", draft_id, 1).unwrap();
        assert_eq!(first, again);
        assert!(first.starts_with('<') && first.ends_with("@Mail.Example.com>"));
        assert!(!first.contains("mailx.local"));
        assert!(!first.contains(draft_id));
        assert!(!first.contains("-r1"));
        // Another revision or draft gets a different id.
        assert_ne!(
            first,
            mirror_message_id("zhang@Mail.Example.com", draft_id, 2).unwrap()
        );
        assert_ne!(
            first,
            mirror_message_id(
                "zhang@Mail.Example.com",
                "00000000-0000-4000-8000-000000000002",
                1
            )
            .unwrap()
        );
        // Only ASCII graphic characters inside the brackets.
        let inner = &first[1..first.len() - 1];
        assert!(
            inner
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b'<' && b != b'>')
        );
    }

    #[test]
    fn bcc_is_only_in_the_envelope() {
        let mut draft = draft();
        draft.bcc = vec![who(Some("秘密"), "secret@example.net")];
        let built = make(&draft, None).unwrap();
        let text = String::from_utf8(built.mime.clone()).unwrap();
        // Match the header, not the substring: the random Message-ID is hex and
        // now and then contains "bcc" by chance.
        assert!(
            !text
                .lines()
                .any(|line| line.to_ascii_lowercase().starts_with("bcc:"))
        );
        assert!(
            MessageParser::default()
                .parse(&built.mime)
                .unwrap()
                .bcc()
                .is_none()
        );
        assert!(!text.contains("secret@example.net"));
        assert_eq!(
            built.envelope.recipients,
            ["li@example.org", "secret@example.net"]
        );
        assert_eq!(built.envelope.from, "zhang@Mail.Example.com");
    }

    #[test]
    fn envelope_recipients_are_deduplicated_case_insensitively() {
        let mut draft = draft();
        draft.to = vec![who(None, "A@Example.org"), who(None, "b@example.org")];
        draft.cc = vec![who(None, "a@example.ORG")];
        draft.bcc = vec![who(None, "B@EXAMPLE.org"), who(None, "c@example.org")];
        let built = make(&draft, None).unwrap();
        assert_eq!(
            built.envelope.recipients,
            ["A@Example.org", "b@example.org", "c@example.org"]
        );
    }

    #[test]
    fn cc_header_is_omitted_when_empty() {
        let built = make(&draft(), None).unwrap();
        assert!(!header_names(&built.mime).contains(&"cc".to_owned()));
    }

    #[test]
    fn replies_carry_threading_headers() {
        let mut draft = draft();
        draft.in_reply_to = Some("<orig@example.org>".into());
        draft.references = Some("<root@example.org> <orig@example.org>".into());
        let built = make(&draft, None).unwrap();
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        assert!(matches!(
            parsed.in_reply_to(),
            ParsedValue::Text(id) if id == "orig@example.org"
        ));
        match parsed.references() {
            ParsedValue::TextList(list) => {
                let ids: Vec<_> = list.iter().map(|id| id.to_string()).collect();
                assert_eq!(ids, ["root@example.org", "orig@example.org"]);
            }
            other => panic!("references: {other:?}"),
        }
    }

    #[test]
    fn at_least_one_recipient_is_required() {
        let mut draft = draft();
        draft.to.clear();
        let error = make(&draft, None).unwrap_err();
        assert_eq!(error.field.as_deref(), Some("draft.recipients"));
    }

    #[test]
    fn header_injection_is_refused_everywhere() {
        let evil = "x\r\nBcc: spy@example.net";
        type Change = Box<dyn Fn(&mut Draft)>;
        let cases: Vec<(&str, Change)> = vec![
            ("draft.subject", Box::new(|d| d.subject = evil.into())),
            ("draft.to", Box::new(|d| d.to[0].name = Some(evil.into()))),
            (
                "draft.to",
                Box::new(|d| d.to[0].address = "a@example.org\r\nBcc: s@example.net".into()),
            ),
            (
                "draft.inReplyTo",
                Box::new(|d| d.in_reply_to = Some("<a@b>\r\nBcc: s@c".into())),
            ),
            (
                "draft.references",
                Box::new(|d| d.references = Some("<a@b>\n<c@d>".into())),
            ),
            (
                "draft.references",
                Box::new(|d| d.references = Some("<a@b> Bcc: s".into())),
            ),
        ];
        for (field, change) in cases {
            let mut draft = draft();
            change(&mut draft);
            let error = make(&draft, None).unwrap_err();
            assert_eq!(error.field.as_deref(), Some(field), "{field}");
        }
        let error = make(&draft(), Some(evil)).unwrap_err();
        assert_eq!(error.field.as_deref(), Some("account.senderName"));
        let error = new_message_id("a@example.org\r\nBcc: s@example.net").unwrap_err();
        assert_eq!(error.field.as_deref(), Some("account.emailAddress"));
        let mut ok = draft();
        ok.subject = "ok".into();
        let error = build(&OutgoingMessage {
            sender_address: "zhang@example.com",
            sender_name: None,
            reply_to: None,
            draft: &ok,
            message_id: "<a@b>\r\nBcc: s@c",
            date: date(),
            attachments: &[],
            inline_images: &[],
        })
        .unwrap_err();
        assert_eq!(error.field.as_deref(), Some("messageId"));
    }

    #[test]
    fn addresses_lettre_would_accept_but_the_local_rules_refuse_stay_refused() {
        for address in [
            "\"quoted local\"@example.org",
            "用户@example.org",
            "a@例え.jp",
        ] {
            let mut draft = draft();
            draft.to = vec![who(None, address)];
            assert!(make(&draft, None).is_err(), "{address}");
        }
    }

    fn make_with(attachments: &[AttachmentData]) -> BuiltMessage {
        let id = new_message_id("zhang@Mail.Example.com").unwrap();
        build(&OutgoingMessage {
            sender_address: "zhang@Mail.Example.com",
            sender_name: None,
            reply_to: None,
            draft: &draft(),
            message_id: &id,
            date: date(),
            attachments,
            inline_images: &[],
        })
        .unwrap()
    }

    fn file(name: &str, media_type: &str, bytes: Vec<u8>) -> AttachmentData {
        AttachmentData {
            file_name: name.into(),
            media_type: media_type.into(),
            bytes,
        }
    }

    #[test]
    fn no_attachments_keeps_the_alternative_layout() {
        let built = make_with(&[]);
        let text = String::from_utf8(built.mime.clone()).unwrap();
        assert!(text.contains("Content-Type: multipart/alternative"));
        assert!(!text.contains("multipart/mixed"));
        assert!(!text.contains("Content-Disposition"));
        // Byte-for-byte what the plain builder produced before attachments existed.
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        assert_eq!(parsed.attachment_count(), 0);
        assert!(text.contains("text/plain; charset=utf-8"));
    }

    #[test]
    fn attachments_go_into_multipart_mixed_after_the_alternative() {
        let payload: Vec<u8> = (0..=255).cycle().take(5000).collect();
        let built = make_with(&[
            file("report.pdf", "application/pdf", payload.clone()),
            file("notes.txt", "text/plain", b"hello".to_vec()),
        ]);
        assert!(built.mime.is_ascii(), "the snapshot must stay pure ASCII");
        let text = String::from_utf8(built.mime.clone()).unwrap();
        assert!(text.contains("Content-Type: multipart/mixed"));
        assert!(
            text.find("multipart/alternative").unwrap() < text.find("report.pdf").unwrap(),
            "the written body comes first, then the files"
        );
        assert!(text.lines().all(|line| line.len() <= 998));
        // Base64 body lines stay within 76 columns.
        assert!(
            text.lines()
                .filter(|line| !line.contains(':')
                    && !line.starts_with("--")
                    && !line.starts_with(' '))
                .all(|line| line.len() <= 76)
        );
        let parsed = MessageParser::default().parse(&built.mime).unwrap();
        assert_eq!(
            parsed.body_text(0).unwrap().trim().replace("\r\n", "\n"),
            "正文\n第二行"
        );
        assert_eq!(parsed.attachment_count(), 2);
        let first = parsed.attachment(0).unwrap();
        assert_eq!(first.attachment_name(), Some("report.pdf"));
        assert_eq!(first.contents(), payload.as_slice());
        let second = parsed.attachment(1).unwrap();
        assert_eq!(second.attachment_name(), Some("notes.txt"));
        assert_eq!(second.contents(), b"hello");
        assert!(text.contains("Content-Disposition: attachment; filename=\"report.pdf\""));
        assert!(text.contains("Content-Transfer-Encoding: base64"));
    }

    #[test]
    fn chinese_and_very_long_file_names_use_rfc2231_and_rfc2047() {
        let long = format!("{}.docx", "很长的文件名".repeat(30));
        for name in ["季度报告 终稿.pdf", long.as_str(), "quote\"back\\slash.txt"] {
            let built = make_with(&[file(name, "application/pdf", b"x".to_vec())]);
            assert!(built.mime.is_ascii(), "{name}");
            let text = String::from_utf8(built.mime.clone()).unwrap();
            assert!(text.lines().all(|line| line.len() <= 998), "{name}");
            let parsed = MessageParser::default().parse(&built.mime).unwrap();
            let part = parsed.attachment(0).unwrap();
            assert_eq!(part.attachment_name(), Some(name));
            assert_eq!(part.contents(), b"x");
            if !name.is_ascii() {
                assert!(text.contains("filename*"), "{name}");
                assert!(text.contains("name=\"=?utf-8?b?"), "{name}");
            }
        }
    }

    #[test]
    fn a_hostile_media_type_falls_back_to_octet_stream() {
        let built = make_with(&[file("a.bin", "x/y\r\nBcc: evil@example.com", b"x".to_vec())]);
        let text = String::from_utf8(built.mime).unwrap();
        assert!(!text.contains("evil@example.com"));
        assert!(text.contains("application/octet-stream; name=\"a.bin\""));
    }

    const A: &str = "0123456789abcdef0123456789abcdef@mail.example.com";
    const B: &str = "fedcba9876543210fedcba9876543210@mail.example.com";

    fn image(content_id: &str, name: &str) -> InlineImageData {
        InlineImageData {
            content_id: content_id.to_owned(),
            file: AttachmentData {
                file_name: name.to_owned(),
                media_type: "image/png".into(),
                bytes: vec![0x89, b'P', b'N', b'G', 1, 2, 3],
            },
        }
    }

    fn build_with(
        draft: &Draft,
        attachments: &[AttachmentData],
        inline_images: &[InlineImageData],
    ) -> String {
        let id = new_message_id("zhang@Mail.Example.com").unwrap();
        let built = build(&OutgoingMessage {
            sender_address: "zhang@Mail.Example.com",
            sender_name: None,
            reply_to: None,
            draft,
            message_id: &id,
            date: date(),
            attachments,
            inline_images,
        })
        .unwrap();
        String::from_utf8(built.mime).unwrap()
    }

    /// Every `Content-Type` value in document order, a cheap outline of the tree.
    fn outline(raw: &str) -> Vec<String> {
        raw.lines()
            .filter_map(|line| line.strip_prefix("Content-Type: "))
            .map(|value| value.split(';').next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn inline_images_use_related_inside_alternative() {
        let mut draft = draft();
        draft.body_html =
            format!("<p><img src=\"cid:{B}\"><img src=\"cid:{A}\"><img src=\"cid:{B}\"></p>");
        // `A` is declared first but appears second; unreferenced `C` is ignored.
        let images = [
            image(A, "a.png"),
            image(B, "b.png"),
            image("00000000000000000000000000000000@mail.example.com", "c.png"),
        ];
        let raw = build_with(&draft, &[], &images);
        assert_eq!(
            outline(&raw),
            [
                "multipart/alternative",
                "text/plain",
                "multipart/related",
                "text/html",
                "image/png",
                "image/png"
            ]
        );
        let parsed = MessageParser::default().parse(raw.as_bytes()).unwrap();
        let ids: Vec<_> = parsed
            .attachments()
            .map(|part| part.content_id().unwrap().to_owned())
            .collect();
        assert_eq!(ids, [B, A], "first appearance, each sent once");
        let part = parsed.attachments().next().unwrap();
        assert_eq!(part.attachment_name(), Some("b.png"));
        assert!(raw.contains("Content-Disposition: inline; filename=\"b.png\""));
        assert!(raw.contains(&format!("Content-ID: <{B}>")));
        assert!(raw.contains("Content-Transfer-Encoding: base64"));
    }

    #[test]
    fn inline_images_and_attachments_nest_related_inside_mixed() {
        let mut draft = draft();
        draft.body_html = format!("<p><img src=\"cid:{A}\"></p>");
        let files = [AttachmentData {
            file_name: "报告.pdf".into(),
            media_type: "application/pdf".into(),
            bytes: b"%PDF".to_vec(),
        }];
        let raw = build_with(&draft, &files, &[image(A, "图.png")]);
        assert_eq!(
            outline(&raw),
            [
                "multipart/mixed",
                "multipart/alternative",
                "text/plain",
                "multipart/related",
                "text/html",
                "image/png",
                "application/pdf"
            ]
        );
        assert!(raw.is_ascii(), "non-ASCII file names are encoded");
        let parsed = MessageParser::default().parse(raw.as_bytes()).unwrap();
        let names: Vec<_> = parsed
            .attachments()
            .map(|part| part.attachment_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["图.png", "报告.pdf"]);
    }

    #[test]
    fn without_sent_images_the_layout_is_unchanged() {
        let plain = build_with(&draft(), &[], &[]);
        assert_eq!(
            outline(&plain),
            ["multipart/alternative", "text/plain", "text/html"]
        );
        // An unreferenced inline image is not sent, so nothing becomes `related`.
        let unreferenced = build_with(&draft(), &[], &[image(A, "a.png")]);
        assert_eq!(outline(&unreferenced), outline(&plain));
    }

    #[test]
    fn replace_date_header_updates_only_the_date_and_keeps_body_intact() {
        let mut message = draft();
        message.subject = "周报 Scheduled".into();
        let files = [AttachmentData {
            file_name: "报告.pdf".into(),
            media_type: "application/pdf".into(),
            bytes: b"%PDF-1.4\nDate: fake-body-line\r\n".to_vec(),
        }];
        let offset = FixedOffset::east_opt(8 * 3600).unwrap();
        let original = offset.with_ymd_and_hms(2026, 12, 10, 9, 0, 0).unwrap();
        let updated = offset.with_ymd_and_hms(2026, 12, 6, 15, 30, 0).unwrap();
        let built = build(&OutgoingMessage {
            sender_address: "me@example.com",
            sender_name: Some("Me"),
            reply_to: None,
            draft: &message,
            message_id: "<sched-1@example.com>",
            date: original,
            attachments: &files,
            inline_images: &[],
        })
        .unwrap();

        let rewritten = replace_date_header(&built.mime, updated);
        let parsed = MessageParser::default().parse(&rewritten).unwrap();
        assert_eq!(parsed.message_id(), Some("sched-1@example.com"));
        assert_eq!(parsed.subject(), Some("周报 Scheduled"));
        assert_eq!(parsed.date().unwrap().to_timestamp(), updated.timestamp());
        let part = parsed.attachments().next().unwrap();
        assert_eq!(part.attachment_name(), Some("报告.pdf"));
        assert_eq!(part.contents(), b"%PDF-1.4\nDate: fake-body-line\r\n");
    }
}
