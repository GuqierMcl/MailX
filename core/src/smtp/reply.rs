//! SMTP reply parsing (RFC 5321 §4.2) and sanitizing of server text.

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

use super::SmtpLogin;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};

const MAX_LINE_BYTES: u64 = 2048;
const MAX_LINES: usize = 100;
pub(crate) const MAX_TEXT_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoFail {
    Eof,
    Io,
    Malformed,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reply {
    pub code: u16,
    /// Text of each reply line, without the code and separator.
    pub lines: Vec<String>,
}

impl Reply {
    pub(crate) fn text(&self) -> String {
        self.lines.join(" ")
    }
}

/// Reads one possibly multiline reply. Never reads past its final line.
pub(crate) async fn read_reply<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Reply, IoFail> {
    let mut code = None;
    let mut lines = Vec::new();
    loop {
        let mut raw = Vec::new();
        let read = (&mut *reader)
            .take(MAX_LINE_BYTES)
            .read_until(b'\n', &mut raw)
            .await
            .map_err(|_| IoFail::Io)?;
        if read == 0 {
            return Err(IoFail::Eof);
        }
        if !raw.ends_with(b"\n") {
            // Either too long or cut off by the end of the stream.
            return Err(if raw.len() as u64 >= MAX_LINE_BYTES {
                IoFail::Malformed
            } else {
                IoFail::Eof
            });
        }
        let line = raw.strip_suffix(b"\n").unwrap_or(&raw);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() < 3 || !line[..3].iter().all(u8::is_ascii_digit) {
            return Err(IoFail::Malformed);
        }
        let line_code = u16::from(line[0] - b'0') * 100
            + u16::from(line[1] - b'0') * 10
            + u16::from(line[2] - b'0');
        if !(200..600).contains(&line_code) || code.is_some_and(|code| code != line_code) {
            return Err(IoFail::Malformed);
        }
        code = Some(line_code);
        let (more, text) = match line.get(3) {
            None => (false, &line[3..]),
            Some(b' ') => (false, &line[4..]),
            Some(b'-') => (true, &line[4..]),
            Some(_) => return Err(IoFail::Malformed),
        };
        lines.push(String::from_utf8_lossy(text).into_owned());
        if lines.len() > MAX_LINES {
            return Err(IoFail::Malformed);
        }
        if !more {
            return Ok(Reply {
                code: line_code,
                lines,
            });
        }
    }
}

/// One word as an enhanced status code (RFC 3463), e.g. `5.3.4`. A trailing
/// full stop or a surrounding bracket is ignored.
pub(crate) fn enhanced_status(word: &str) -> Option<(u8, u8, u8)> {
    let word = word.trim_matches(|c: char| !c.is_ascii_digit());
    let mut parts = word.split('.');
    let class = parts.next()?.parse::<u8>().ok()?;
    let subject = parts.next()?.parse::<u8>().ok()?;
    let detail = parts.next()?.parse::<u8>().ok()?;
    (parts.next().is_none() && matches!(class, 2 | 4 | 5)).then_some((class, subject, detail))
}

/// Whether the reply text names the message size as the reason: enhanced status
/// `5.3.4` (message too big) or `5.2.3` (administrative limit). Only those two
/// codes; a bare `552` can also mean a full mailbox and stays a generic server
/// failure (sending.md section 16.4).
pub(crate) fn names_size_limit(text: &str) -> bool {
    text.split_whitespace()
        .any(|word| matches!(enhanced_status(word), Some((5, 3, 4) | (5, 2, 3))))
}

/// Recognize longer base64 echoes even when a provider wraps a credential in
/// its own payload. Process whole tokens before masking known substrings.
fn mask_encoded_tokens(mut text: &str, user: &str, password: &str) -> String {
    let alphabet = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '-' | '_');
    let mut masked = String::with_capacity(text.len());
    while let Some(start) = text.find(alphabet) {
        masked.push_str(&text[..start]);
        text = &text[start..];
        let end = text.find(|c| !alphabet(c)).unwrap_or(text.len());
        let token = &text[..end];
        let rest = text[end..].trim_start_matches('=');
        let padded = &text[..text.len() - rest.len()];
        let sensitive = padded.len() >= 16
            && STANDARD_NO_PAD
                .decode(token)
                .or_else(|_| URL_SAFE_NO_PAD.decode(token))
                .is_ok_and(|bytes| {
                    [password, user].iter().any(|value| {
                        !value.is_empty()
                            && bytes
                                .windows(value.len())
                                .any(|window| window == value.as_bytes())
                    })
                });
        masked.push_str(if sensitive { "[redacted]" } else { padded });
        text = rest;
    }
    masked.push_str(text);
    masked
}

/// Mask the credential and its SASL encodings before flattening and truncating
/// the reply. No decoded token or provider-supplied credential enters storage.
pub(crate) fn sanitize(text: &str, login: &SmtpLogin) -> String {
    let Ok(credential) = login.credential.secret() else {
        return "Server response".into();
    };
    let password = credential.expose_secret();
    let user = &login.username;
    let mut masked = mask_encoded_tokens(text, user, password);
    if !password.is_empty() {
        for encoded in [
            STANDARD.encode(format!("user={user}\x01auth=Bearer {password}\x01\x01")),
            STANDARD.encode(format!("{user}\0{user}\0{password}")),
            STANDARD.encode(format!("\0{user}\0{password}")),
            STANDARD.encode(password),
        ] {
            masked = masked.replace(&encoded, "[redacted]");
        }
        masked = masked.replace(password, "[redacted]");
    }
    let flat: String = masked
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(MAX_TEXT_CHARS).collect()
}
