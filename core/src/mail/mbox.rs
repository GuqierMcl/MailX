//! mboxrd reading and writing for local folders.
//!
//! mboxrd escapes a body line matching `^>*From ` with one more `>`, so a
//! reader can tell a message boundary (`From `) apart from body text. Export
//! writes the exact stored bytes; import turns one level of quoting back.

use std::io::{BufRead, Error as IoError};

/// A line that starts with this begins a new message.
const ENVELOPE: &[u8] = b"From ";

/// One stored message is capped so a crafted mbox cannot exhaust memory.
const MAX_MESSAGE_BYTES: usize = crate::mail::render::MAX_MESSAGE_BYTES;

/// Removes one `>` from every body line that mboxrd escaping could have added.
fn unescape_line(line: &[u8]) -> &[u8] {
    let mut index = 0;
    while index < line.len() && line[index] == b'>' {
        index += 1;
    }
    if index > 0 && line[index..].starts_with(ENVELOPE) {
        &line[1..]
    } else {
        line
    }
}

/// Splits an mboxrd stream into the messages it holds.
pub(crate) struct MboxrdReader<R> {
    reader: R,
    pending: Option<Vec<u8>>,
    /// Whether an envelope has been seen, so body `>From` quoting is expected.
    quoted: bool,
    finished: bool,
}

impl<R: BufRead> MboxrdReader<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            pending: None,
            quoted: false,
            finished: false,
        }
    }

    /// The next message, or `None` at the end of the stream. A stream without
    /// any envelope is treated as one message, so a mislabeled file is not
    /// silently ignored.
    pub(crate) fn next_message(&mut self) -> Result<Option<Vec<u8>>, IoError> {
        if self.finished {
            return Ok(None);
        }
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = self.reader.read_until(b'\n', &mut line)?;
            if read == 0 {
                self.finished = true;
                return Ok(self.pending.take().filter(|message| !message.is_empty()));
            }
            if line.starts_with(ENVELOPE) {
                self.quoted = true;
                // An empty stretch between envelopes is not a message.
                if let Some(message) = self.pending.replace(Vec::new())
                    && !message.is_empty()
                {
                    return Ok(Some(message));
                }
                continue;
            }
            match self.pending.as_mut() {
                Some(message) => {
                    if message.len().saturating_add(line.len()) > MAX_MESSAGE_BYTES {
                        return Err(IoError::new(
                            std::io::ErrorKind::InvalidData,
                            "message exceeds the supported size",
                        ));
                    }
                    let (body, ending) = match line.strip_suffix(b"\n") {
                        Some(body) => (body, Some(b"\n".as_slice())),
                        None => (line.as_slice(), None),
                    };
                    let body = if self.quoted {
                        unescape_line(body)
                    } else {
                        body
                    };
                    message.extend_from_slice(body);
                    if let Some(ending) = ending {
                        message.extend_from_slice(ending);
                    }
                }
                None => self.pending = Some(line.clone()),
            }
        }
    }
}

/// Appends one message with its envelope line. The message ends with a newline
/// so the next envelope starts a line; the stored bytes are otherwise untouched.
pub(crate) fn write_mboxrd(out: &mut Vec<u8>, envelope: &str, raw: &[u8]) {
    out.extend_from_slice(ENVELOPE);
    out.extend_from_slice(envelope.as_bytes());
    out.push(b'\n');
    let mut start = 0;
    for index in 0..=raw.len() {
        if index == raw.len() || raw[index] == b'\n' {
            let line = &raw[start..index];
            let mut quoted = 0;
            while quoted < line.len() && line[quoted] == b'>' {
                quoted += 1;
            }
            if line[quoted..].starts_with(ENVELOPE) {
                out.push(b'>');
            }
            out.extend_from_slice(line);
            if index < raw.len() {
                out.push(b'\n');
            }
            start = index + 1;
        }
    }
    if !raw.ends_with(b"\n") {
        out.push(b'\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read_all(bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut reader = MboxrdReader::new(Cursor::new(bytes));
        let mut messages = Vec::new();
        while let Some(message) = reader.next_message().unwrap() {
            messages.push(message);
        }
        messages
    }

    #[test]
    fn splits_on_envelopes_and_keeps_body_bytes() {
        let stream = b"From a@example.test Mon Jan  1 00:00:00 2026\nSubject: One\n\nfirst\n\
                       From b@example.test Mon Jan  1 00:00:00 2026\nSubject: Two\n\nsecond\n";
        assert_eq!(
            read_all(stream),
            vec![
                b"Subject: One\n\nfirst\n".to_vec(),
                b"Subject: Two\n\nsecond\n".to_vec(),
            ]
        );
    }

    #[test]
    fn unescapes_one_quoting_level_for_from_lines() {
        let stream = b"From a@example.test Mon Jan  1 00:00:00 2026\n>From body\n>>From body\n";
        assert_eq!(read_all(stream), vec![b"From body\n>From body\n".to_vec()]);
    }

    #[test]
    fn export_and_import_round_trip_from_lines() {
        let raw = b"Subject: Escaped\n\nFrom the start\n>From once\n>>From twice\nlast\n";
        let mut mbox = Vec::new();
        write_mboxrd(&mut mbox, "a@example.test Mon Jan  1 00:00:00 2026", raw);
        assert!(mbox.windows(10).any(|window| window == b"\n>From the"));
        assert!(mbox.windows(12).any(|window| window == b"\n>>From once"));
        assert_eq!(read_all(&mbox), vec![raw.to_vec()]);
    }

    #[test]
    fn a_stream_without_an_envelope_reads_as_one_message() {
        assert_eq!(
            read_all(b"Subject: Loose\n\nbody\n"),
            vec![b"Subject: Loose\n\nbody\n".to_vec()]
        );
    }
}
